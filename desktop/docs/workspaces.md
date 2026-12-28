# Local workspaces

A workspace is a canonical Unity project root. A checkout, detached checkout, and second working copy are separate workspaces when they have different paths. Unity is the first project format; the root selector and native preview do not depend on a repository name, remote host, branch, or Project-I asset layout.

| Layer | Responsibility |
|---|---|
| `workspace` | Resolves the project name, owns the per-project copy store, checks local asset metadata, and combines the read-only and copy catalogs. |
| `catalog` / `looks` | Detects Unity asset kinds, resolves project-relative paths and GUIDs. |
| `app` | Stores recent roots, tags and preferences; switches the active catalog; schedules the observation and scan workers; protects the currently edited preview during a refresh. |
| `audio`, `vfx`, `look`, `transfer` | Run the native previews and tools using the selected asset’s root. Edits export new files. Bundle import targets the copy store, never the live checkout. |

- **Identity.** Configuration keys use the canonical path. The managed copy directory uses a SHA-256 of that path. Original asset labels use Unity GUIDs where available; labels for work copies have a separate namespace. Original and imported files may share a relative path without becoming the same catalog row.
- **Remove from the switcher.** Open **워크스페이스 설정… → 등록된 프로젝트 → 등록 해제**. The source, imported copies, exports, and labels stay on disk; reopen the original folder to register it again. Removing the active workspace closes it and discards in-memory edits that were not exported.
- **Change detection.** Only the active project is watched while the app is running. The background worker observes file paths and metadata under `Assets` (including `.meta` files and referenced textures). A stable change triggers a rescan. Rechecks are cheap relative to parsing every prefab on every tick and do not read the contents of large audio files just to detect changes. Clean previews are invalidated when relevant assets change. A current dirty preview keeps its old data so it can be exported before the user explicitly reloads it.
- **Trust boundary.** The app neither uses repository credentials nor runs Git or Unity. Fetching, rebasing, changing branches, and LFS hydration happen in the development environment. A source's applicable Unity paths are resolved within that source. Explicit exports cannot target a known live source, even if removed from the switcher; incoming files go into the copy store instead.
- **Dependency boundary.** Resolve Unity dependencies within the source that owns the asset. Full bundles retain their dependency paths and `.meta` files. Single-file imports do not automatically pull source dependencies, and mixed results export as separate source/copy bundles. Git LFS pointers are not copied as if they were payloads.
- **Extension point.** Keep additional project formats behind catalog discovery and dependency resolution. They can share workspace identity, the copy store, persistence, and the refresh UI; preview capabilities and the source path rules remain adapter-specific. Unity is the only implemented format.

No source project is shipped. Tests generate temporary projects and synthetic fixtures.
