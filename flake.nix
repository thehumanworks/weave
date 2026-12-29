{
  description = "Weave — a terminal canvas for executable workflows";
  inputs.nixpkgs.url = "github:NixOS/nixpkgs/23bf3288d87fd6d46b0f2ef6e7050b770839f5d6";

  outputs = { self, nixpkgs }:
    let
      eachSystem = nixpkgs.lib.genAttrs [
        "aarch64-darwin" "x86_64-darwin" "aarch64-linux" "x86_64-linux"
      ];
    in {
      packages = eachSystem (system:
        let pkgs = nixpkgs.legacyPackages.${system};
        in {
          default = pkgs.rustPlatform.buildRustPackage {
            pname = "weave";
            version = (builtins.fromTOML (builtins.readFile ./Cargo.toml)).package.version;
            src = self;
            cargoLock.lockFile = ./Cargo.lock;
            # Keep the SQLite version and compile options identical to Cargo.
            # Nixpkgs' cargo setup hook otherwise selects a system library.
            preBuild = "unset LIBSQLITE3_SYS_USE_PKG_CONFIG";
            nativeCheckInputs = [ pkgs.git ];
            meta.mainProgram = "weave";
          };
        });
      devShells = eachSystem (system:
        let pkgs = nixpkgs.legacyPackages.${system};
        in {
          default = pkgs.mkShell {
            packages = with pkgs; [
              rustc cargo rustfmt clippy tlaplus git
              (python3.withPackages (ps: with ps; [ pyte jsonschema ]))
            ];
          };
        });
    };
}
