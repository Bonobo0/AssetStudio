# Desktop interface

The desktop app uses the [Apple Human Interface Guidelines](https://developer.apple.com/design/human-interface-guidelines/designing-for-macos/) as a design reference. The workspace and media controls are egui; file/folder open and save use platform dialogs. On macOS, unregistering a workspace uses an AppKit alert with Cancel as the default.

- The window follows a three-column [split view](https://developer.apple.com/design/human-interface-guidelines/split-views): a source list of asset kinds with counts, a two-line asset list, and the detail workspace. The [toolbar](https://developer.apple.com/design/human-interface-guidelines/toolbars) shows **Asset Studio** on the left with the current repository name underneath as the workspace switcher. 가져오기 and 내보내기 stay on the right. Location, kind, tags and audio category sit in a collapsible 정보 section above each preview.
- Rows in the source list and asset list are left-aligned. Selection uses the accent fill with white text, the way a macOS sidebar does. Favorites show a ★ at the end of the row and a toggle beside the title.
- Light and dark follow the OS setting. Chrome is neutral gray. Blue marks selection, focus and the one primary action in each area (재생, 편집본 내보내기, 폴더 열기). Orange with a ⚠ glyph marks warnings, such as an asset that only has a Git LFS pointer or a texture that falls back to a stand-in. Red is reserved for errors and clipping. Asset data and preview colors are unchanged.
- Workspace settings and audio editing use the same neutral form groups and leading labels. **등록된 프로젝트** handles workspace registration; **현재 프로젝트** exposes auto-refresh and the copy folder. Advanced path entry stays under **경로로 열기**. Keep hints out of the main layout unless a warning or next action is necessary. Text fields and controls have a visible 1 px border, so empty fields are visible before they are focused.
- Text and secondary text keep at least 4.5:1 contrast against every surface they are drawn on, in both appearances. The `neutral_labels_have_readable_contrast` test checks this.
- On macOS the app asks Core Text for the system UI font, [SF Pro](https://developer.apple.com/design/human-interface-guidelines/typography). The font is read from the operating system. No Apple font file is included. Hangul uses Apple SD Gothic Neo where available. Inter and a regular Noto Sans KR UI subset are embedded at build time, so Windows/Linux and macOS systems without the relevant native face still render Latin and Hangul without installing fonts. See [bundled font provenance and licenses](../fonts/README.md).
- Asset rows have text labels; a warning is shown as a glyph and text, never by color alone. Search is available with Command/Ctrl+F. Asset paths, errors and media provenance remain available as text.

For visual verification on a Mac, launch the app and check the sidebar and waveform in both appearances. Verify that a long asset name truncates without displacing the toolbar. For the actual local font check, run:

```sh
cargo test --locked --manifest-path desktop/Cargo.toml sf_system_face_is_usable
```

The repository dropdown lists recent local projects and contains workspace settings. The status bar indicates whether local refresh is active. When an open preview has unexported edits, a source change refreshes the library without replacing that preview; the inspector offers an explicit way to discard the edits and open the latest revision.
