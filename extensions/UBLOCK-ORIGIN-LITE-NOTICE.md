This application bundles uBlock Origin Lite, an independent GPL-3.0 extension by Raymond Hill.

- Upstream project: https://github.com/uBlockOrigin/uBOL-home
- Source revision: `1fa52935f7f2c05f6940652bbd65f665275aab63`
- uBlock submodule revision: `7603773c4f6b9fa08850618275adb841941ecbeb`
- Build command: `make -C uBlock mv3-chromium`

The bundled Chromium package excludes only the generated `rulesets/debug/` data, which is not referenced by the extension manifest. The complete GPL-3.0 license is in `UBLOCK-ORIGIN-LITE-GPL-3.0.txt`; the corresponding source revisions and build instructions are available at the upstream project and submodule links above.
