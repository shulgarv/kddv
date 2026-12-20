{
  description = "KDDV — просмотрщик КТ на Rust";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-26.05";
  # Версия Crane для nixpkgs 26.05.
  inputs.crane.url = "github:ipetkov/crane?rev=5fd3efe6550462a93f5478f57b9076a9abe6cfbc";

  outputs = { self, nixpkgs, crane }:
    let
      forAllSystems = nixpkgs.lib.genAttrs [ "x86_64-linux" "aarch64-linux" ];
    in
    {
      packages = forAllSystems (system:
        let
          kddv = nixpkgs.legacyPackages.${system}.callPackage ./nix/kddv.nix { inherit crane; };
        in {
          inherit kddv;
          default = kddv;
          kddv-native = kddv;
        });

      apps = forAllSystems (system:
        let
          kddv = {
            type = "app";
            program = "${self.packages.${system}.kddv}/bin/kddv";
            meta.description = "Открыть KDDV";
          };
        in {
          inherit kddv;
          default = kddv;
          kddv-native = kddv;
        });

      devShells = forAllSystems (system:
        let pkgs = nixpkgs.legacyPackages.${system};
        in {
          default = pkgs.mkShell {
            packages = [
              (pkgs.python3.withPackages (ps: [ ps.pydicom ]))
              pkgs.cargo
              pkgs.rustc
              pkgs.rustfmt
              pkgs.stdenv.cc
            ];
            shellHook = ''
              # Для тестов wgpu без обёртки приложения.
              export LD_LIBRARY_PATH="${pkgs.lib.makeLibraryPath [ pkgs.vulkan-loader ]}''${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
              echo "KDDV: nix run . | python3 verification/native-check.py full"
            '';
          };
        });

      formatter = forAllSystems (system: nixpkgs.legacyPackages.${system}.nixfmt);
    };
}
