{
  description = "KDDV — клавиатурный DICOM-просмотрщик: локальный сервер (Python и Rust) и патчи сборки OHIF 3.13.12";

  # Единственный источник версии пакетов. Ветка пинится в flake.lock —
  # см. `nix flake update` и `git diff flake.lock`.
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";

  # Crane — библиотека сборки Rust: зависимости отдельным выводом, чтобы
  # правка native/src не пересобирала 300+ крейтов. Своих inputs у Crane нет.
  # Ревизия — последняя до "Drop support for nixpkgs-26.05": свежий Crane
  # требует nixpkgs-26.11 и ругается предупреждением на каждом вычислении.
  inputs.crane.url = "github:ipetkov/crane?rev=5fd3efe6550462a93f5478f57b9076a9abe6cfbc";

  outputs = { self, nixpkgs, crane }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      # Одинаковые наборы outputs для каждой поддерживаемой архитектуры.
      forAllSystems = f: nixpkgs.lib.genAttrs systems
        (system: f self system nixpkgs.legacyPackages.${system});
    in
    {
      # packages.<system>.default → браузерная дорога (kddv-local); окно
      # Electron — отдельный output kddv-desktop, его и запускает kddv-open
      # в /etc/nixos/home.nix. Оба собираются с Rust-сервером kddv-server.
      packages = forAllSystems (self: system: pkgs: {
        default = self.packages.${system}.kddv-local;
        # Rust-сервер — общая часть обоих пакетов, поэтому передаётся явно:
        # callPackage ищет аргументы в nixpkgs, а этот output принадлежит флейку.
        kddv-server = pkgs.callPackage ./nix/kddv-server.nix { };
        kddv-local = pkgs.callPackage ./nix/kddv-local.nix { inherit (self.packages.${system}) kddv-server; };
        kddv-desktop = pkgs.callPackage ./nix/kddv-desktop.nix { inherit (self.packages.${system}) kddv-server; };
        # Экспериментальный Rust-просмотрщик: отдельный пакет, Electron и
        # сервер не затрагивает. Crane передаётся явно: его нет в nixpkgs,
        # это отдельный flake-input.
        kddv-native = pkgs.callPackage ./nix/kddv-native.nix { inherit crane; };
      });

      # apps.<system>.default → `nix run` / `nix run .#`
      apps = forAllSystems (_self: _system: pkgs: {
        default = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.kddv-local}/bin/kddv-local";
          meta.description = "Запустить KDDV на http://127.0.0.1:3000/localbasic";
        };
        kddv-desktop = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.kddv-desktop}/bin/kddv-desktop";
          meta.description = "Открыть KDDV в отдельном окне (Electron)";
        };
        kddv-native = {
          type = "app";
          program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.kddv-native}/bin/kddv-native";
          meta.description = "Открыть KDDV Native (Rust, синтетический кадр)";
        };
      });

      # `nix develop` → окружение для правки скриптов и проверок из verification/
      devShells = forAllSystems (_self: _system: pkgs: {
        default = pkgs.mkShell {
          packages = (with pkgs; [
            nodejs_22      # verification/*.cjs
            curl
            unzip
            jq
          ]) ++ [
            # pydicom той же версии, что в requirements-conversion.txt
            (pkgs.python3.withPackages (ps: [ ps.pydicom ]))
            # Rust-сервер (server/): cargo build и cargo test.
            pkgs.cargo
            pkgs.rustc
            pkgs.rustfmt
            pkgs.stdenv.cc
          ];
          shellHook = ''
            # cargo test запускает wgpu без обёртки приложения Native.
            export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [ pkgs.vulkan-loader ]}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
            echo "KDDV dev shell: python $(python3 -V 2>&1 | cut -d' ' -f2), node $(node -v)"
            echo "  KDDV_SITE=\$PWD/www cargo run --manifest-path server/Cargo.toml  # сервер"
            echo "  KDDV_SITE=\$PWD/www nix run .  # запустить пакет из flake"
            echo "  node verification/test-missing-position.cjs"
            echo "  cd server && cargo test     # Rust-сервер: тесты разбора"
            echo "  python3 verification/compare-metadata.py DIR  # паритет с pydicom"
          '';
        };
      });

      formatter = forAllSystems (_self: _system: pkgs: pkgs.nixfmt);
    };
}
