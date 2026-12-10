{
  description = "clfl: say what you want done on your Cloudflare account (or any MCP server with OAuth)";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";

  outputs = { self, nixpkgs }:
    let
      systems = [ "x86_64-linux" "aarch64-linux" ];
      each = f: nixpkgs.lib.genAttrs systems (s: f nixpkgs.legacyPackages.${s});
      clflFor = pkgs: pkgs.rustPlatform.buildRustPackage {
        pname = "clfl";
        version = (nixpkgs.lib.importTOML ./Cargo.toml).package.version;
        src = nixpkgs.lib.cleanSourceWith {
          src = ./.;
          filter = p: _: !(nixpkgs.lib.hasInfix "/.verify" p || nixpkgs.lib.hasInfix "/target" p || nixpkgs.lib.hasInfix "/eval/" p);
        };
        cargoLock = {
          lockFile = ./Cargo.lock;
          outputHashes."spirivia-infer-client-0.1.0" = "sha256-ljBW6uiQFudOH+fpkDWnPTHjiySRC3KP3+2jkoyOq2U=";
          outputHashes."spirivia-ipc-0.1.0" = "sha256-ljBW6uiQFudOH+fpkDWnPTHjiySRC3KP3+2jkoyOq2U=";
          outputHashes."spirivia-paths-0.1.0" = "sha256-ljBW6uiQFudOH+fpkDWnPTHjiySRC3KP3+2jkoyOq2U=";
        };
        meta = { mainProgram = "clfl"; license = nixpkgs.lib.licenses.mit; };
      };
    in {
      # static: one musl binary with no runtime dependencies, for the release artifacts
      packages = each (pkgs: {
        default = clflFor pkgs;
        clfl = clflFor pkgs;
        static = clflFor pkgs.pkgsStatic;
      });

      apps = each (pkgs: {
        default = { type = "app"; program = "${clflFor pkgs}/bin/clfl"; };
      });

      devShells = each (pkgs: {
        default = pkgs.mkShell {
          packages = with pkgs; [ cargo rustc clippy rustfmt rust-analyzer python3 curl jq ];
          CARGO_BUILD_JOBS = "4";
        };
      });

      checks = each (pkgs:
        let clfl = clflFor pkgs; in {
          # cargo test runs inside the package build (doCheck)
          build = clfl;
          clippy = clfl.overrideAttrs (o: {
            pname = "clfl-clippy";
            nativeBuildInputs = o.nativeBuildInputs ++ [ pkgs.clippy ];
            buildPhase = "cargo clippy --offline --all-targets -j 4 -- -D warnings";
            doCheck = false;
            installPhase = "touch $out";
          });
          # the verify-clfl journeys, against the skill's fake OAuth + MCP server, in the sandbox
          journeys = pkgs.runCommand "clfl-journeys" {
            nativeBuildInputs = with pkgs; [ python3 bash coreutils curl util-linux procps gnugrep jq ];
          } ''
            cp -r ${./.claude/skills/verify-clfl/helpers} helpers; chmod -R u+w helpers
            for f in helpers/*.py; do sed -i '1s|.*|#!${pkgs.python3}/bin/python3|; /^#! nix-shell/d' "$f"; done
            for f in helpers/*.sh; do sed -i '1s|.*|#!${pkgs.bash}/bin/bash|; /^#! nix-shell/d' "$f"; done
            export HOME=$TMPDIR/home; mkdir -p $HOME
            export CLFL_BIN=${clfl}/bin/clfl CLFL_EVIDENCE_ROOT=$TMPDIR/evidence CLFL_HELPERS=$PWD/helpers
            bash ${./tests/journeys.sh} nixcheck
            mkdir -p $out; cp -r $TMPDIR/evidence/* $out/
          '';
        });
    };
}
