# blueclaw 계획

## 목표

ZMK 기반 분할 키보드(Ferris Sweep, Urchin 등)의 좌우 배터리 잔량을 트레이의 꽃게 집게발 두 개에 표시하는 상주 앱. 선택 펌웨어 모듈이 있으면 현재 레이어와 선택된 Bluetooth 프로파일도 표시한다.

대상 OS는 macOS와 Windows.

## 범위

포함:

- 좌우 반쪽 배터리 잔량을 집게발 채움으로 표시
- 트레이 메뉴: 좌우 정확한 %, 이 호스트와의 연결 여부, 키보드 선택, 로그인 시 실행, 종료
- 반대쪽 잔량이 안 보일 때 펌웨어 설정 안내
- 선택 펌웨어 모듈을 넣은 키보드: 이 호스트로 입력할 때는 레이어를, 다른 프로파일을 선택하면 그 번호를 아이콘에 표시한다. 실제 입력 경로는 메뉴에서 확인한다.
- 보정된 실제 잔량: ZMK가 보내는 값을 LiPo 방전 곡선으로 보정해 표시
- 남은 일수 추정과 마지막 충전 후 경과일
- 충전 중 표시

제외:

- 창 UI, 잔량 히스토리 그래프
- Linux
- USB로만 연결된 키보드

## 전제

- 키보드 펌웨어는 ZMK이고, 호스트와 Bluetooth로 연결되어 있다.
- 잔량 표시는 stock ZMK만으로 동작한다. 레이어와 프로파일 표시는 [선택 모듈](#펌웨어-모듈-선택)을 넣은 키보드에서만 동작한다.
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
| 번들링 | [`cargo-packager`](https://github.com/crabnebula-dev/cargo-packager) | `cargo build`는 실행 파일만 만든다. macOS `.app`/`.dmg`와 Windows 설치 파일(NSIS)을 만들어 준다 |
| 로그인 시 실행 | `auto-launch` | macOS와 Windows 공통 |
| 설정 파일 | `serde` + `toml` | 키보드별 설정을 사람이 고칠 수 있는 파일로 저장 |
| 설정·기록 경로 | `dirs` | OS별 앱 데이터 폴더 |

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
- stock ZMK는 레이어와 프로파일을 호스트에 알리지 않는다. 레이어 전환은 키보드 MCU 안에서만 일어나고, ZMK Studio RPC에도 해당 조회가 없다 ([zmk-studio-messages](https://github.com/zmkfirmware/zmk-studio-messages/tree/main/proto/zmk)).
- 모듈에서 쓸 값은 ZMK 내부 API에 있다: `zmk_keymap_highest_layer_active()` ([keymap.h](https://github.com/zmkfirmware/zmk/blob/main/app/include/zmk/keymap.h)), `zmk_ble_active_profile_index()`와 `zmk_ble_profile_index()` ([ble.h](https://github.com/zmkfirmware/zmk/blob/main/app/include/zmk/ble.h)).
- ZMK가 보내는 %는 전압의 직선 환산값이다: `mv * 2 / 15 - 459`, 3450mV 이하는 0, 4200mV 이상은 100 ([battery_common.c](https://github.com/zmkfirmware/zmk/blob/main/app/module/drivers/sensor/battery/battery_common.c)). 이 범위 밖의 전압은 되돌릴 수 없다.
- LiPo 곡선은 Maxim/ADI AN4189 표 1(60분 휴지 후 개방 전압)을 쓴다. 값은 [battery-percent](https://github.com/AlixANNERAUD/battery-percent/blob/main/src/battery_percent.c)에 정리된 표를 따른다.

## 구조

```mermaid
flowchart LR
  P[주변부 반쪽] -->|split BLE| C[중앙 반쪽]
  C -->|Battery Service x2, notify| B[ble 스레드: bluest + tokio]
  C -.->|선택 모듈: 레이어, 프로파일 notify| B
  B -->|EventLoopProxy| M[main 스레드: winit]
  M --> R[icon::render]
  R --> T[tray-icon + 메뉴]
```

```
src/main.rs     winit 루프, 트레이, 메뉴, 로그인 시 실행
src/ble.rs      연결된 키보드 탐색, 잔량 읽기, notify 구독, probe 명령
src/model.rs    BLE 이벤트, 설정, 기록에서 아이콘과 메뉴 내용을 만든다 (순수)
src/icon.rs     render(icon, width, height) -> RGBA 순수 함수
src/battery.rs  보정, 남은 일수 추정, 충전 감지 (순수 함수)
src/history.rs  잔량 기록 파일
src/config.rs   키보드별 설정
src/module.rs   펌웨어 모듈 값 해석
examples/icons.rs   아이콘 상태별 견본과 앱 아이콘 생성
assets/         앱 아이콘
packaging/      macOS Info.plist 추가 항목
zephyr/module.yml   ZMK 모듈 선언, firmware/를 가리킨다
firmware/       선택 모듈: Kconfig, CMakeLists.txt, GATT 서비스
justfile        앱과 펌웨어 빌드 명령 (`just`으로 목록 확인)
```

- ble 스레드는 상태가 바뀔 때만 main 스레드로 이벤트를 보낸다.
- main 스레드는 표시 상태가 실제로 달라졌을 때만 아이콘을 다시 그린다.

## 잔량 모델

ZMK가 보내는 값은 전압의 직선 환산이라 방전 끝 무렵에 실제보다 높게 나온다. 예를 들어 ZMK의 40%는 약 3.74V이고, LiPo 곡선에서는 약 20%다.

- **보정:** 받은 %를 전압으로 되돌리고, LiPo 곡선으로 잔량을 구한 뒤, 0%를 보드가 실제로 끊기는 전압에 맞춰 다시 편다. ZMK의 1%는 7.5mV 폭이라서 그 구간의 가운데 값(`(pct + 459) × 7.5 + 3.75`mV)을 쓴다.
  - 0% 전압은 키보드별 설정이고 기본값은 3600mV다. Totem 한쪽이 3.61~3.64V에서 끊기기 시작했다는 보고 하나에 근거한 값이다 ([zmk-next-battery](https://github.com/rleyvasal/zmk-next-battery)).
  - ZMK가 100을 보내면 100%로 본다. 0을 보내면 중앙 반쪽은 0%, 주변부 반쪽은 "아직 못 받음"으로 본다.
  - 연료 게이지가 달린 보드를 위해 키보드별로 끌 수 있다.
- **남은 일수:** 마지막 충전이 끝난 뒤의 기록에서 하루 평균 소모량을 구해 남은 잔량을 나눈다. 기록이 24시간 이상이고 3% 이상 줄었을 때만 표시한다.
- **충전 감지:** 받은 %가 최근 최저값보다 3 이상 오른 채로 두 번 연속 들어오면 충전 중으로 본다. 한 번만 튀는 값은 부하가 빠질 때도 나오기 때문이다. 충전 중 최고값보다 2 이상 내려가면 충전이 끝난 것으로 본다. 그 사이 최저값보다 10 이상 올랐을 때만 "충전했다"로 기록하고 남은 일수 계산을 새로 시작한다. 이미 100% 근처면 감지하지 못한다.
- **기록:** 값이 바뀔 때마다 시각, 키보드, 반쪽, 받은 %를 로컬 파일에 덧붙인다. 그래프는 그리지 않는다.

## 펌웨어 모듈 (선택)

레이어와 프로파일을 보려는 사용자만 넣는다. 모듈이 없는 키보드에서는 잔량만 표시한다.

- 모듈은 이 저장소에 함께 둔다. 루트의 `zephyr/module.yml`이 `firmware/`를 가리킨다.
- 사용자가 할 일: `config/west.yml`에 이 저장소를 추가하고 `.conf`에 `CONFIG_ZMK_BLUECLAW=y` 한 줄을 넣는다. 이 옵션이 잔량 설정 두 줄도 함께 켠다(Kconfig `imply`).
- 중앙 반쪽 펌웨어에만 들어간다.
- 커스텀 GATT 서비스 하나를 노출한다. 암호화된 연결에서만 읽을 수 있다. ZMK가 HID 서비스(키 입력)에 거는 보호와 같은 수준이다.

| characteristic | 속성 | 내용 |
|---|---|---|
| `state` | read, notify | 형식 버전, 출력 경로(없음/USB/BLE), 활성 프로파일 번호, 가장 높은 활성 레이어 번호 (각 1바이트) |
| `host_profile` | read | 이 값을 읽는 호스트의 프로파일 번호 |

- 출력 경로와 프로파일은 ZMK가 선택한 endpoint에서 가져온다(`zmk_endpoint_get_selected()`, `zmk_endpoint_changed` 이벤트). 중앙 반쪽을 USB로 꽂으면 활성 BLE 프로파일은 그대로인데 입력은 USB로 가기 때문이다.
- 레이어는 `zmk_layer_state_changed` 이벤트로 갱신한다.
- 레이어 변화는 입력을 받는 호스트에만, endpoint 변화는 연결된 모든 호스트에 notify한다.
- 앱은 출력 경로가 BLE이고 프로파일 번호가 `host_profile`과 같을 때만 "이 기기로 입력 중"으로 본다.
- 앱은 모르는 형식 버전을 받으면 레이어와 프로파일 표시를 끄고 잔량만 보여준다.

## 직접 빌드

- **트레이 앱:** Rust와 `just`가 있으면 `just build`로 `target/release`에 실행 파일을 만든다. Windows에서는 Git Bash에서 실행한다. `cargo install cargo-packager --locked` 후 `just bundle`로 macOS `.app` 또는 Windows 설치 파일을 만든다. 앱 빌드·실행에는 Docker가 필요 없다.
- **Ferris Sweep 왼쪽:** BlueClaw 옆에 정본 `zmk-urchin`을 둔다. Docker가 실행 중인 macOS 또는 Linux(Windows는 Linux용 Docker CLI가 있는 WSL)에서 다음을 실행한다.

  ```sh
  just firmware-setup  # 최초 1회, west 의존성을 바꾸거나 업데이트할 때
  just firmware        # nice_nano//zmk + cradio_left. 완성된 UF2 경로를 출력한다.
  ```

- 다른 설정 저장소는 `BLUECLAW_ZMK_CONFIG`로 지정한다. 키맵·`.conf`만 바꿨다면 `just firmware`만 다시 실행한다. 오른쪽은 `just shield=cradio_right firmware`. Urchin 왼쪽은 정본의 디스플레이와 Studio 옵션까지 지정한다:

  ```sh
  just shield="urchin_left nice_view_adapter nice_view_gem" firmware -DSNIPPET=studio-rpc-usb-uart -DCONFIG_ZMK_STUDIO=y
  ```

- 빌드는 플래시하지 않는다. macOS에서 복사하려면 대상 반쪽 **하나만** 부트로더 모드로 연결하고 같은 설정으로 `just flash`를 실행한다. 이미지·보드·마운트 위치를 확인한 뒤에만 복사하며, 같은 설정/보드/실드로 다시 빌드하면 이전 이미지가 교체된다.

## 아이콘 규칙

- 트레이 아이콘은 좌우 집게발 두 개뿐이다. 꽃게 몸통은 그리지 않는다. 몸통이 있으면 집게발이 작아져 잔량을 읽기 어렵다. 꽃게 전체 그림은 앱 아이콘에만 쓴다.
- 채움은 손목에서 집게 끝까지의 높이를 기준으로 아래부터 올라온다. 아이콘의 투명한 여백은 잔량에 포함하지 않는다.
- [macOS 최종안](assets/tray-designs/macos.png)은 긴 갈고리 모양의 두 집게를 29×18pt(레티나 58×36px)에 그린다.
- [Windows 최종안](assets/tray-designs/windows.png)은 32px 디자인을 기준으로 한다. 16·20px에서는 집게 사이의 틈을 넓히고 작은 이빨과 관절선을 생략한다. 정사각형을 가득 채우려고 집게를 세로로 늘리지 않는다.
- 각 반쪽의 표시 잔량을 기준으로 평소에는 흰색, 20% 이하에서는 노란색, 10% 이하에서는 빨간색을 쓴다. 트레이 메뉴의 **Battery colors**에서 두 임계값을 바꾸면 즉시 적용되고 재시작 후에도 유지된다. 충전 중에도 색은 잔량을 나타내고, 충전 여부는 메뉴에 표시한다.
- 잔량을 받지 못한 반쪽은 윤곽선만 그린다.
- 키보드가 연결되어 있지 않으면 두 집게발의 윤곽선을 반투명하게 그려 메뉴 막대가 비쳐 보이게 한다. 연결됐지만 값이 없을 때의 흰 윤곽선과 같은 그림을 흐리게 한 것이다.
- 집게발의 테두리(어두운 바깥선과 그 위의 밝은 선)는 잔량 표시 여부와 관계없이 같은 밝기로 그린다. 윤곽선만 있는 집게와 잔량이 찬 집게의 테두리가 다르게 보이지 않게 하기 위해서다.
- 정확한 %는 툴팁과 메뉴에 둔다.
- 기본은 중앙 반쪽이 왼쪽, `"Peripheral 0"`이 붙은 값이 오른쪽 집게발이다. 다른 조합(중앙이 오른쪽인 키보드, 동글 뒤의 두 반쪽)은 메뉴의 "Claws"에서 고른다. ZMK는 쓰지 않는 주변부 자리도 값으로 노출하므로 자동으로 추측하지 않는다.
- 키보드 두 대가 동시에 연결되면 마지막으로 연결됐거나 notify를 보낸 쪽을 표시하고, 메뉴에서 고정할 수 있다.
- ZMK 키보드만 표시한다. 제조사 이름이 `ZMK Project`이거나, 주변부 잔량 또는 모듈이 있으면 ZMK로 본다. 배터리가 있는 마우스 같은 기기는 무시한다.
- 모듈이 있고 이 기기로 입력 중이면, 기본 레이어가 아닐 때 두 집게발 사이에 레이어 번호 배지를 겹쳐 그린다. 배지는 자리를 따로 차지하지 않고 집게발 안쪽 가장자리만 가린다.
- 상세 메뉴의 레이어와 Bluetooth 프로파일 번호는 키맵과 똑같이 0부터 센다. `Layer 0 (base)`는 기본 레이어, `프로파일 0`은 `BT_SEL 0`으로 고르는 첫 슬롯이다. 이 기기로 BLE 입력을 받을 때는 아이콘의 레이어 배지를 꺼도 메뉴에서 가장 높은 활성 레이어를 확인할 수 있다.
- BLE 연결이 유지된 채 **다른 프로파일**이 선택되면 두 집게의 채움을 없애고 밝은 테두리 사이에 선택된 슬롯 번호를 표시한다. 번호는 ZMK와 같은 0부터 시작하며, 레이어 표시를 꺼도 보인다. 이 호스트의 프로파일로 돌아오면 잔량 표시로 복귀한다.
- 선택된 슬롯과 실제 입력 경로는 다를 수 있다. USB 입력·출력 없음은 메뉴에 따로 적고 레이어를 표시하지 않는다. 모듈이나 이 호스트의 슬롯을 읽지 못하면 다른 프로파일로 추측하지 않고 잔량만 보여준다. 모듈의 변경 알림을 구독하지 못하거나 알림이 한 번도 오기 전에 끊기면, 처음 읽은 값을 현재 값처럼 두지 않고 잔량만 보여준다. BLE 연결 자체가 끊기면 마지막 번호도 지운다.

## 단계

1. **펌웨어 준비**
   - `.conf` 두 줄을 켜고 플래시한다.
   - 완료 기준: BLE 스캐너 앱에서 0x180F 서비스가 2개 보인다.
   - macOS는 본딩된 키보드의 GATT 목록을 캐시해서, 플래시 후 그대로 두면 값을 엉뚱한 자리에서 읽는다. 호스트에서 키보드를 제거하고 `&bt BT_CLR` 후 다시 페어링한 다음 확인한다.
2. **BLE 스파이크 (CLI)**
   - `bluest`로 연결된 키보드를 찾아 좌우 %를 출력한다.
   - macOS에서는 번들 없이 터미널에서 실행한다. 시스템 설정 → 개인정보 보호 및 보안 → Bluetooth에서 쓰는 터미널 앱을 허용해 둔다. 7단계 패키징에 의존하지 않는다.
   - 터미널 권한으로 안 되면 `build.rs`에서 링커 인자 `-sectcreate __TEXT __info_plist`로 `Info.plist`를 바이너리에 넣는 방법을 시도한다(미확인).
   - 완료 기준: macOS와 Windows 양쪽에서 좌우 값이 나오고, 잔량 변화가 notify로 들어온다.
   - 가장 큰 리스크라서 먼저 한다.
3. **잔량 모델**
   - 보정, 남은 일수 추정, 충전 감지를 순수 함수로 구현하고 기록 파일을 붙인다.
   - 완료 기준: 단위 테스트 통과. 실제 키보드에 충전기를 꽂고 뽑아 충전 감지 임계값을 확인한다.
4. **아이콘 렌더러**
   - `render(icon, width, height)`를 구현한다.
   - 완료 기준: Windows 16·20·24·32px와 macOS 58×36px에서 두 집게의 입이 열려 있고, 잔량·경고색·레이어 및 프로파일 배지가 구별된다. `just icons`로 밝은 배경과 어두운 배경의 결과를 비교한다.
5. **트레이 셸**
   - `winit` + `tray-icon` + 메뉴를 붙이고 ble 스레드와 연결한다.
   - 완료 기준: 실제 키보드 잔량이 양쪽 OS 트레이에 반영된다.
6. **선택 모듈**
   - `firmware/`에 ZMK 모듈을 만들고, 앱은 해당 서비스가 있을 때만 구독한다.
   - 완료 기준: 레이어를 바꾸면 아이콘 숫자가 바뀌고, `&bt BT_SEL`로 프로파일을 바꾸면 메뉴와 아이콘이 바뀐다. 모듈 없는 펌웨어에서는 잔량만 표시된다.
   - 플래시 후 서비스가 안 보이면 1단계처럼 다시 페어링한 다음 확인한다.
7. **패키징**
   - macOS `.app`(`NSBluetoothAlwaysUsageDescription`, `LSUIElement`), Windows 실행 파일(콘솔 창 없음), 로그인 시 실행, GitHub Actions 릴리스.
   - 완료 기준: 릴리스 산출물을 새로 설치해 권한 요청부터 트레이 표시까지 동작한다.

## 리스크

- **`bluest`가 같은 UUID 서비스 두 개를 양쪽 OS에서 모두 열거하는지:** 2단계에서 확인한다. 안 되면 `objc2-core-bluetooth`와 `windows` crate를 직접 쓴다.
- **16px에서 벡터가 뭉개질 가능성:** `tiny-skia` 결과가 흐리면 크기별 손그림 마스크 합성으로 바꾼다.
- **macOS 서명:** 서명하지 않으면 첫 실행이 Gatekeeper에 막힌다. README에 해제 방법을 적는다.
- **Windows 트레이 숨김:** 새 아이콘은 기본적으로 오버플로 영역에 들어간다. 사용자가 직접 고정해야 한다.
- **펌웨어 설정 장벽:** 주변부 잔량은 `.conf` 두 줄이 필요하다. 설정 전에도 중앙 반쪽 집게발은 채워지게 하고, 메뉴에서 설정 방법을 안내한다.
- **모듈 유지보수:** ZMK 내부 API가 바뀌면 모듈 빌드가 깨진다. 2026년 2월에도 endpoint 함수 이름이 바뀌었다 ([zmk-layer-hud 문서](https://github.com/rafaelromao/zmk-layer-hud/blob/main/docs/zmk-setup.md)). ZMK `main` 기준으로 맞추고 CI에서 모듈을 빌드한다.
- **레이어 숫자 깜빡임:** hold 레이어는 누르는 동안만 숫자가 바뀐다. 거슬리면 메뉴에서 끌 수 있게 한다.
- **16px에서 레이어 배지:** 5×7px 배지가 7px 폭 집게발의 안쪽 1~2px을 가린다. 잔량은 바깥쪽으로 읽는다.
- **보정 곡선의 정확도:** 곡선은 휴지 상태 전압 기준이고 셀마다 다르다. 사용 중에는 전압이 내려앉아 실제보다 낮게 나올 수 있다. 키보드별로 보정을 끄거나 0% 전압을 바꿀 수 있게 한다.
- **충전 감지:** 전압 상승으로 추정하는 방식이고 실제 키보드에서 확인하지 않았다.
