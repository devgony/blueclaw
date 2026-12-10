# blueclaw 계획

## 목표

ZMK 기반 분할 키보드(Ferris Sweep, Urchin 등)의 좌우 반쪽 배터리 잔량을, 파란 꽃게 트레이 아이콘의 좌우 집게발이 채워진 정도로 보여주는 상주 앱.

대상 OS는 macOS와 Windows.

## 범위

포함:

- 좌우 반쪽 배터리 잔량을 집게발 채움으로 표시
- 트레이 메뉴: 좌우 정확한 %, 이 호스트와의 연결 여부, 키보드 선택, 로그인 시 실행, 종료
- 반대쪽 잔량이 안 보일 때 펌웨어 설정 안내

제외:

- 레이어 번호, Bluetooth 프로파일 번호 ([제외한 기능](#제외한-기능) 참고)
- 창 UI, 잔량 히스토리 그래프
- Linux
- USB로만 연결된 키보드

## 전제

- 키보드 펌웨어는 ZMK이고, 호스트와 Bluetooth로 연결되어 있다.
- 앱은 stock ZMK만으로 동작한다. 사용자에게 펌웨어 모듈 추가를 요구하지 않는다.
- 중앙(central) 반쪽 잔량은 BLE 빌드 기본값으로 노출된다.
- 주변부(peripheral) 반쪽 잔량은 사용자가 `.conf`에 아래 두 줄을 넣고 재플래시해야 노출된다 ([ZMK 문서](https://zmk.dev/docs/config/battery)).

  ```kconfig
  CONFIG_ZMK_SPLIT_BLE_CENTRAL_BATTERY_LEVEL_FETCHING=y
  CONFIG_ZMK_SPLIT_BLE_CENTRAL_BATTERY_LEVEL_PROXY=y
  ```

## 기술 스택

| 역할 | 선택 | 이유 |
|---|---|---|
| 언어 | Rust | macOS와 Windows를 한 코드베이스로 덮는 상주 프로세스 |
| 트레이, 메뉴 | [`tray-icon`](https://github.com/tauri-apps/tray-icon) | Tauri가 쓰는 것과 같은 crate. 메뉴(`muda`) 포함 |
| 이벤트 루프 | `winit` | 창 없이 main 스레드 루프만 필요 |
| BLE | [`bluest`](https://docs.rs/bluest/latest/bluest/struct.Adapter.html) | OS에 이미 연결된 기기를 스캔 없이 가져온다 |
| 비동기 런타임 | `tokio` (BLE 스레드 전용) | `bluest`가 async API |
| 아이콘 렌더링 | `tiny-skia` | 잔량에 따라 비트맵을 런타임에 생성 |
| 번들링 | `cargo-packager` | macOS `.app`, Windows 설치 파일 |
| 로그인 시 실행 | `auto-launch` | macOS와 Windows 공통 |

검토 후 제외한 것:

- **Tauri:** 창 UI가 없으면 웹뷰와 JS 툴체인만 얹힌다. 같은 문제를 푸는 [zmk-battery-center](https://github.com/kot149/zmk-battery-center)는 Tauri를 쓰지만 macOS 메뉴바 그리기는 `objc2-app-kit`으로, BLE는 `bluest`로 직접 한다.
- **btleplug:** macOS 백엔드가 서비스를 `HashMap<Uuid, ServiceInternal>`로 보관한다 ([internal.rs](https://github.com/deviceplug/btleplug/blob/master/src/corebluetooth/internal.rs)). ZMK는 같은 UUID(0x180F)의 서비스를 두 개 노출하므로 하나가 덮어써질 것으로 추정한다.
- **Swift + C# 네이티브:** 코드베이스가 둘이 된다.
- **Python (bleak + pystray):** 배포물이 무겁다.

## 설계 근거

- ZMK는 주변부 반쪽 잔량을 두 번째 Battery Service(0x180F)로 노출한다. 각 Battery Level 값에는 `"Peripheral N"` 설명자(0x2901)가 붙어 있어 어느 반쪽인지 구분할 수 있다 ([central_bas_proxy.c](https://github.com/zmkfirmware/zmk/blob/main/app/src/split/bluetooth/central_bas_proxy.c)).
- 잔량은 notify로 온다. 최초 1회 읽고 이후에는 구독만 하며, 폴링하지 않는다.
- ZMK는 여러 호스트에 동시에 연결된 상태로 남고, 활성 프로파일의 호스트만 키 입력을 받는다 ([ZMK 문서](https://zmk.dev/docs/features/bluetooth)). 그래서 다른 호스트로 입력 중이어도 잔량은 읽을 수 있다.
- macOS는 Bluetooth를 쓰는 프로세스에 `NSBluetoothAlwaysUsageDescription`을 요구한다. 배포물은 이 키가 든 `.app` 번들이어야 한다. 개발 중에는 Bluetooth 권한을 받은 터미널 앱에서 실행하면 번들 없이 동작한다 ([btleplug README](https://github.com/deviceplug/btleplug#macos)).

## 구조

```mermaid
flowchart LR
  P[주변부 반쪽] -->|split BLE| C[중앙 반쪽]
  C -->|Battery Service x2, notify| B[ble 스레드: bluest + tokio]
  B -->|EventLoopProxy| M[main 스레드: winit]
  M --> R[icon::render]
  R --> T[tray-icon + 메뉴]
```

```
src/main.rs     winit 루프, 트레이, 메뉴
src/ble.rs      연결된 키보드 탐색, 잔량 읽기, notify 구독
src/icon.rs     render(state, px) -> RGBA 순수 함수
src/config.rs   키보드별 설정
assets/         꽃게 원화
```

- ble 스레드는 상태가 바뀔 때만 main 스레드로 이벤트를 보낸다.
- main 스레드는 표시 상태가 실제로 달라졌을 때만 아이콘을 다시 그린다.

## 아이콘 규칙

- 집게발 채움 높이가 해당 반쪽의 잔량이다.
- Windows 100% 배율에서 아이콘은 16×16px이라 집게발 높이가 6px 안팎이다. 채움은 5~6단계로만 표현한다.
- 20% 이하인 집게발은 색을 바꾼다.
- 잔량을 받지 못한 반쪽은 윤곽선만 그린다.
- 키보드가 연결되어 있지 않으면 전체를 회색으로 그린다.
- 정확한 %는 툴팁과 메뉴에 둔다.
- 어느 반쪽이 중앙인지는 키보드별 설정으로 받는다. `"Peripheral 0"`이 붙은 값이 반대쪽 집게발이다.
- 키보드 두 대가 동시에 연결되면 최근에 notify가 온 쪽을 표시하고, 메뉴에서 고정할 수 있다.

## 단계

1. **펌웨어 준비**
   - `.conf` 두 줄을 켜고 플래시한다.
   - 완료 기준: BLE 스캐너 앱에서 0x180F 서비스가 2개 보인다.
   - 안 보이면 호스트가 예전 서비스 목록을 캐시한 것일 수 있다. 호스트에서 키보드를 제거하고 `&bt BT_CLR` 후 다시 페어링한 다음 확인한다.
2. **BLE 스파이크 (CLI)**
   - `bluest`로 연결된 키보드를 찾아 좌우 %를 출력한다.
   - macOS에서는 번들 없이 터미널에서 실행한다. 시스템 설정 → 개인정보 보호 및 보안 → Bluetooth에서 쓰는 터미널 앱을 허용해 둔다. 5단계 패키징에 의존하지 않는다.
   - 터미널 권한으로 안 되면 `build.rs`에서 링커 인자 `-sectcreate __TEXT __info_plist`로 `Info.plist`를 바이너리에 넣는 방법을 시도한다(미확인).
   - 완료 기준: macOS와 Windows 양쪽에서 좌우 값이 나오고, 잔량 변화가 notify로 들어온다.
   - 가장 큰 리스크라서 먼저 한다.
3. **아이콘 렌더러**
   - `render(state, px)`를 구현한다.
   - 완료 기준: 16, 32, 36px PNG 스냅샷 테스트 통과.
4. **트레이 셸**
   - `winit` + `tray-icon` + 메뉴를 붙이고 ble 스레드와 연결한다.
   - 완료 기준: 실제 키보드 잔량이 양쪽 OS 트레이에 반영된다.
5. **패키징**
   - macOS `.app`(`NSBluetoothAlwaysUsageDescription`, `LSUIElement`), Windows 실행 파일(콘솔 창 없음), 로그인 시 실행, GitHub Actions 릴리스.
   - 완료 기준: 릴리스 산출물을 새로 설치해 권한 요청부터 트레이 표시까지 동작한다.

## 리스크

- **`bluest`가 같은 UUID 서비스 두 개를 양쪽 OS에서 모두 열거하는지:** 2단계에서 확인한다. 안 되면 `objc2-core-bluetooth`와 `windows` crate를 직접 쓴다.
- **16px에서 벡터가 뭉개질 가능성:** `tiny-skia` 결과가 흐리면 크기별 손그림 마스크 합성으로 바꾼다.
- **macOS 서명:** 서명하지 않으면 첫 실행이 Gatekeeper에 막힌다. README에 해제 방법을 적는다.
- **Windows 트레이 숨김:** 새 아이콘은 기본적으로 오버플로 영역에 들어간다. 사용자가 직접 고정해야 한다.
- **펌웨어 설정 장벽:** 주변부 잔량은 `.conf` 두 줄이 필요하다. 설정 전에도 중앙 반쪽 집게발은 채워지게 하고, 메뉴에서 설정 방법을 안내한다.

## 제외한 기능

레이어 번호와 프로파일 번호는 stock ZMK가 호스트에 알리지 않는다.

- 레이어 전환은 키보드 MCU 안에서만 일어나고 호스트에는 결과 키코드만 간다.
- ZMK Studio RPC에도 레이어 상태나 프로파일 조회가 없다 ([zmk-studio-messages](https://github.com/zmkfirmware/zmk-studio-messages/tree/main/proto/zmk)).
- 표시하려면 커스텀 ZMK 모듈이 필요하다. 사용자마다 제3자 펌웨어 코드를 빌드에 넣어야 하고, ZMK 버전이 바뀔 때마다 모듈을 유지보수해야 해서 제외했다.
- 모듈 없이 알 수 있는 것은 "이 호스트에 연결됨/아님"뿐이다.
