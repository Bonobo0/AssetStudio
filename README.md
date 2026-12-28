# Asset Studio

로컬 Unity 프로젝트의 VFX, SFX, BGM, 셰이더, 조명을 미리 보고 편집하는 Rust·egui 데스크톱 앱입니다. Unity를 실행하지 않고 자체 프리뷰를 그립니다.

```sh
cargo run --locked --release --manifest-path desktop/Cargo.toml
```

앱의 **Asset Studio 아래 리포명 → 프로젝트 폴더 열기…**에서 `Assets`와 `ProjectSettings`가 있는 로컬 프로젝트를 선택하세요. 원본은 읽기 전용이며, 파일 변경은 앱이 실행 중일 때 자동 반영됩니다. 편집본은 별도 폴더에 저장합니다.

[설치 및 사용법](desktop/README.md) · [워크스페이스 구조](desktop/docs/workspaces.md)
