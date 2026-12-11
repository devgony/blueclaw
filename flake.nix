{
  description = "Status dashboard for ZMK keyboards, especially split keyboards";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";

  outputs =
    { self, nixpkgs }:
    let
      inherit (nixpkgs) lib;
      # The tray app runs on macOS and Windows; of those, Nix builds macOS,
      # and nixpkgs has packages for Apple silicon only.
      systems = [ "aarch64-darwin" ];
      cargo = (lib.importTOML ./Cargo.toml).package;

      package =
        pkgs:
        let
          # macOS ends a process that uses Bluetooth unless it runs from a
          # bundle whose Info.plist says why. The reason is the one in
          # packaging/Info.plist, which the other builds use: keep them alike.
          infoPlist = pkgs.writeText "Info.plist" (
            lib.generators.toPlist { escape = true; } {
              CFBundleExecutable = cargo.name;
              CFBundleIconFile = cargo.name;
              CFBundleIdentifier = "io.github.devgony.blueclaw";
              CFBundleInfoDictionaryVersion = "6.0";
              CFBundleName = cargo.name;
              CFBundlePackageType = "APPL";
              CFBundleShortVersionString = cargo.version;
              CFBundleVersion = cargo.version;
              # A menu bar item only: no Dock icon.
              LSUIElement = true;
              NSBluetoothAlwaysUsageDescription = "blueclaw reads the battery level of your keyboard over Bluetooth.";
              NSHighResolutionCapable = true;
            }
          );
        in
        pkgs.rustPlatform.buildRustPackage {
          pname = cargo.name;
          inherit (cargo) version;

          src = lib.fileset.toSource {
            root = ./.;
            fileset = lib.fileset.unions [
              ./Cargo.toml
              ./Cargo.lock
              ./src
              ./examples
            ];
          };
          cargoLock.lockFile = ./Cargo.lock;

          nativeBuildInputs = [ pkgs.libicns ];

          postInstall = ''
            bundle=$out/Applications/blueclaw.app/Contents
            mkdir -p $bundle/MacOS $bundle/Resources
            mv $out/bin/blueclaw $bundle/MacOS/blueclaw
            cp ${infoPlist} $bundle/Info.plist
            png2icns $bundle/Resources/blueclaw.icns ${./assets/icon.png}

            # Started through a symlink, the executable would not be taken for
            # the bundle's: start it where it lies.
            cat > $out/bin/blueclaw <<EOF
            #!/bin/sh
            exec "$bundle/MacOS/blueclaw" "\$@"
            EOF
            chmod +x $out/bin/blueclaw
          '';

          meta = {
            inherit (cargo) description;
            homepage = cargo.repository;
            license = lib.licenses.mit;
            mainProgram = cargo.name;
            platforms = lib.platforms.darwin;
          };
        };
    in
    {
      packages = lib.genAttrs systems (system: {
        default = package nixpkgs.legacyPackages.${system};
      });

      overlays.default = final: _: { blueclaw = package final; };
    };
}
