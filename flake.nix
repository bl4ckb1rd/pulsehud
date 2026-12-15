{
  description = "PulseHUD — Lightweight pure-Rust Wayland layer-shell system monitor HUD";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
  };

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      forAllSystems = f: nixpkgs.lib.genAttrs systems (system: f nixpkgs.legacyPackages.${system});
    in
    {
      packages = forAllSystems (pkgs: rec {
        pulsehud = pkgs.rustPlatform.buildRustPackage {
          pname = "pulsehud";
          version = "0.1.0";
          src = self;

          cargoLock = {
            lockFile = ./Cargo.lock;
          };

          nativeBuildInputs = [ pkgs.pkg-config ];
          buildInputs = [
            pkgs.wayland
            pkgs.libxkbcommon
            pkgs.fontconfig
          ];

          postInstall = ''
            install -Dm644 packaging/systemd/pulsehud.service \
              $out/lib/systemd/user/pulsehud.service
            substituteInPlace $out/lib/systemd/user/pulsehud.service \
              --replace-fail "/usr/bin/pulsehud" "$out/bin/pulsehud"
            install -Dm644 config.example.toml \
              $out/share/doc/pulsehud/config.example.toml
          '';

          meta = with pkgs.lib; {
            description = "Lightweight pure-Rust Wayland layer-shell system monitor HUD with native KDE frosted blur";
            license = licenses.gpl3Plus;
            platforms = platforms.linux;
            mainProgram = "pulsehud";
          };
        };

        default = pulsehud;
      });
    };
}
