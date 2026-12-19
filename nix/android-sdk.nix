# Android SDK + NDK voor de native Android-build van p2000-ui (zie scripts/build-android.sh, docs/APPS.md).
# Bouwen (licentie wordt geaccepteerd, dus --impure):
#   nix build --impure --no-link --print-out-paths --file nix/android-sdk.nix
# De SDK staat dan onder <out>/libexec/android-sdk (ANDROID_SDK_ROOT).
let
  np = builtins.getFlake "nixpkgs";
  pkgs = import np {
    system = "x86_64-linux";
    config.android_sdk.accept_license = true;
    config.allowUnfree = true;
  };
in
(pkgs.androidenv.composeAndroidPackages {
  platformVersions = [ "34" ];
  buildToolsVersions = [ "34.0.0" ];
  includeNDK = true;
  ndkVersions = [ "27.0.12077973" ];
  includeEmulator = false;
  includeSystemImages = false;
}).androidsdk
