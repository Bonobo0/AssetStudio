# Asset Studio · Rust / egui

[데스크톱 UI와 시스템 폰트 설정](docs/interface.md) · [워크스페이스 구조](docs/workspaces.md)

로컬 Unity 프로젝트의 미디어를 훑고, 조정하고, 내보내는 **독립 데스크톱 앱**입니다.
이 앱은 Unity를 설치하거나 실행하지 않습니다. 프로젝트 원본이나 샘플은 저장소에 포함하지 않습니다.
파티클과 룩 프리뷰는 앱 내부에서 계산합니다.

## 실행

Rust **1.88 이상**이 필요합니다. 이 저장소 루트에서:

~~~sh
cargo run --locked --release --manifest-path desktop/Cargo.toml -- --workspace /path/to/Project-I
~~~

- **macOS**: 최초 Rust 빌드에 Xcode Command Line Tools가 필요할 수 있습니다. 재생은 기기의 CoreAudio를 사용합니다.
- **Linux**: 일반적인 X11/Wayland + OpenGL 환경이 필요합니다. 기본 빌드의 재생은 ALSA를 사용합니다.
  Debian/Ubuntu 패키지 예: build-essential, pkg-config, libasound2-dev, libgl1, xdg-desktop-portal, fonts-noto-cjk.
  배포판에 맞는 포털 백엔드(예: xdg-desktop-portal-gtk)도 설치하세요. GUI 파일 선택이 없는 환경에서는
  **워크스페이스** 창에서 원본 경로를 직접 입력하거나, 대상 탭에 파일을 드롭할 수 있습니다.
- **Windows**: Rust의 MSVC 도구 체인과 Visual Studio C++ Build Tools가 필요합니다. 재생은 WASAPI를 사용합니다.
- 오디오 개발 라이브러리를 설치할 수 없는 개발 환경에서는 Cargo에 **--no-default-features**를 추가하세요.
  재생은 비활성화되지만 파형, 편집, WAV 내보내기와 나머지 기능은 작동합니다.
- macOS에서는 SF Pro와 Apple SD Gothic Neo를 우선 사용합니다. 그 외에는 앱에 내장된 Inter와 Noto Sans KR을
  사용하므로 별도 설치가 필요 없습니다. 환경 변수 MEDIA_STUDIO_FONT로 한글 대체 서체를 지정할 수 있습니다.

## Unity 프로젝트 연결

좌측 상단 **Asset Studio 아래 리포명 → 프로젝트 폴더 열기…**에서 Unity 프로젝트 루트(`Assets`, `ProjectSettings`)를 선택하세요.
여러 프로젝트를 열면 같은 메뉴에서 최근 프로젝트로 전환할 수 있습니다. 같은 이름이어도 경로가 다르면 별개입니다.
**워크스페이스 설정… → 등록된 프로젝트 → 등록 해제**로 목록에서만 지울 수 있습니다. 원본과 저장된 앱 데이터는 유지됩니다.
Project-I의 원하는 Git 브랜치를 개발 환경에서 체크아웃한 다음 그 폴더를 선택하면 됩니다.

- 앱은 선택한 체크아웃의 `Assets`를 **읽기만** 합니다. Unity에서 저장한 미커밋 변경, 외부에서 실행한
  `git pull`·브랜치 전환·`git lfs pull`에 따른 추가·수정·이름 변경·삭제가 실행 중인 앱에 반영됩니다.
  앱 자체는 Git 명령을 실행하지 않으며 원격에만 있는 커밋은 로컬에 받아오기 전까지 표시되지 않습니다.
- 변경 확인은 백그라운드에서 2초 간격으로 수행합니다. 빠르게 이어진 파일 변경은 짧게 기다렸다가 한 번에 반영합니다.
  전체 스캔 시간은 프로젝트 크기에 따라 다릅니다. 워크스페이스 설정에서 프로젝트별 정지나 수동 새로 고침이 가능합니다.
- 가져온 파일과 번들은 원본 밖의 **프로젝트별 앱 폴더**에 복사합니다. 편집본 내보내기는 해당 폴더의 `Exports`를 기본값으로 사용합니다.
  저장 경로는 워크스페이스 설정에서 볼 수 있습니다. 원본 프로젝트에 넣으려면 내보낸 사본을 Unity에서 직접 가져오세요.
  현재 편집 중인 프리뷰는 원본이 바뀌어도 자동으로 버리지 않습니다. 먼저 사본을 저장한 뒤 최신 원본을 열 수 있습니다.
  화면에서 편집 중인 값은 저장된 사본과 달리 앱을 종료하면 복구되지 않습니다.
- 경로가 바뀌면 새 프로젝트로 등록합니다. 프로젝트 내부에서는 Unity .meta GUID를 사용해 이름을 바꾼 에셋의 태그·즐겨찾기를 유지합니다.
  Git LFS 포인터만 있는 WAV는 재생하지 않습니다. 원래 체크아웃에서 `git lfs pull`을 실행하면 됩니다.
- 프로젝트 연결과 파일 변경 확인은 렌더러와 별개입니다. 다른 Unity 프로젝트도 같은 카탈로그·편집 흐름을 사용하지만,
  프리뷰가 정확히 재현하는 셰이더·파티클의 범위는 아래 표와 같습니다.

SFX/BGM 탭의 **가져오기 → 테스트 음원 만들기**는 앱이 합성한 WAV를 프로젝트의 작업 사본 폴더에 저장합니다.

## 도구

| 탭 | 앱 내 미리보기·편집 |
|---|---|
| VFX | Unity ParticleSystem YAML에서 방출, 버스트, 수명, 위치, 크기, 색 및 그라디언트를 읽어 프레임을 시뮬레이션합니다. 시간 이동, 속도, 고정 시드, 카메라 조작, 레이어 수정과 프리팹 사본 내보내기를 지원합니다. |
| SFX / BGM | 모노/스테레오 PCM·float WAV 파형, 구간 자르기, 페이드, 게인, 정규화, 역재생, 루프, PCM16 WAV 저장. 재생은 프로세스 내부에서 작동합니다. |
| Shaders | Project-I ToonCharacter·ToonSurface·ToonGhost의 주요 셰이딩 동작을 다시 구현했습니다. 구체·바닥에서 색, 명암 밴드와 윤곽을 비교하고, Unity 머티리얼·셰이더 파일/의존성과 사용처를 확인합니다. |
| UI Studio | UXML 화면을 열고 요소 표시·속성·인라인 USS를 임시 편집합니다. USS 규칙을 개별 확인하거나 연결된 UXML에서 적용 결과를 봅니다. |
| Lighting | 씬의 Directional / Point / Spot, 환경광과 광원 색·강도·범위 등을 조정합니다. 조명 리그를 룩과 지원되는 Lit 파티클에 재사용합니다. **베이크된 조명**에서 로컬 라이트맵을 열 수 있습니다. |
| URP 후처리 | Lighting에서 로컬 Volume Profile을 선택하면 지원되는 오버라이드를 읽습니다. Shader·Lighting·VFX에서 Bloom, 노출·대비·채도, 톤 매핑, 비네트를 근사합니다. **URP 후처리 → Bloom 샘플**로 확인할 수 있습니다. |

앱의 출력은 **작업용 프리뷰이지 Unity와 픽셀 단위로 동일하지 않습니다**. 임의의 HLSL/Shader Graph를 컴파일하거나
실행하지 않습니다. 지원하지 않는 파티클 모듈, 씬별 물리·게임 스크립트, 카메라별 Volume 합성 및 씬 메시의 베이크/GI 재적용은 별도입니다.
앱에서 편집한 원본은 자동 덮어쓰지 않습니다. 프리팹·머티리얼·씬은 필요 시 별개 사본으로, 룩은 JSON 프리셋으로 저장합니다.

### UI Studio

왼쪽 **UI Studio**에서 프로젝트의 `Assets` 아래 UXML과 USS를 선택합니다. 원본·연결 스타일을 바꾸면 미리보기가 자동으로 갱신됩니다.
UXML은 프로젝트 내부 상대 경로와 `project://database/Assets/…`를 읽고, 로컬 템플릿과 연결 스타일을 적용합니다.
UXML에서 **요소 편집**을 열고, 캔버스나 요소 목록에서 선택하세요. 요소를 숨기거나 원래 숨겨진 요소를 표시하고, 이름·클래스·텍스트·값과
인라인 USS를 바꿔 결과를 볼 수 있습니다. 상위 요소가 숨겨졌으면 상위 요소도 표시해야 합니다.
편집은 열려 있는 앱에서만 유지되며, 요소별 또는 문서 전체를 초기화할 수 있습니다. 원본·템플릿·USS 파일에 저장하지 않습니다. 인라인 USS에 새 이미지 경로를 입력해도 아직 로드되지 않은 파일은 미리보기에 추가되지 않습니다.

USS 단독 보기는 규칙 하나의 선언과 별도 샘플을 표시합니다. 레이아웃이나 상태 선택자의 실제 결과는 **연결된 UXML**에서 확인하세요.
PNG 이미지 필터는 픽셀 경계를 유지하는 **Point**가 기본이며 **Linear**로 바꿀 수 있습니다.
화면 크기·배경을 바꾸거나 **원문** 탭에서 파일을 읽을 수 있습니다.

Project-I의 **StageHud.uxml**에서 **HUD 스킨**을 선택하면 Office(기본)·Sewer·Build·Subway·Window·Server·Frame·Pack 스타일을
비교할 수 있습니다. 연결된 USS의 HUD 클래스와 9슬라이스 PNG를 적용하며, 원본과 요소 편집본에는 클래스가 추가되지 않습니다.
배경 그림은 로컬의 Git LFS 원본이 필요합니다. C#이 그리는 스테이지 마크나 런타임 전환은 실행하지 않습니다.

기본 Label·Button·Toggle·입력창 등, 행·열 Flex 레이아웃, 절대 배치, 클래스·ID·계층 선택자, USS 변수·PNG 배경을 근사합니다.
Unity 테마의 기본 스타일, 상호작용·C#·바인딩·번역, 커스텀 컨트롤, 텍스트에 붙는 사용자 서체, 전환·변형과 패키지/외부 참조는
재현하지 않습니다. `#키`는 원문 그대로 표시합니다. Unity 프로젝트에는 쓰지 않습니다.

### 에셋 이관

- 상단 **가져오기** 또는 파일 드롭: 현재 탭의 WAV, ParticleSystem 프리팹, 셰이더·머티리얼·조명 파일, UXML·USS를
  프로젝트별 앱 폴더의 Assets/MediaStudioDesktop/Imported 아래에 새로 복사합니다. 단일 파일의 외부 참조는 같이 이전되지 않습니다.
- **선택 에셋 번들** / **검색 결과 번들**: 새 .media-studio 폴더에 Assets 상대 경로, Unity .meta, 로컬 의존성,
  SHA-256이 담긴 manifest를 작성합니다. 공유할 때는 폴더 전체를 전달하세요. UPM 및 스크립트는 포함되지 않으며
  미해결 참조와 누락된 Git LFS 본문은 manifest에 표시합니다. 원본과 작업 사본을 함께 내보내면 원본별로 번들을 나눕니다. 표준 .unitypackage나 빌드 결과물이 아닙니다.
- **번들 가져오기**: 이전에 내보낸 폴더를 고릅니다. 해시와 GUID를 검증하고, 다른 내용의 기존 에셋은 덮어쓰지 않습니다.
- 즐겨찾기·태그·SFX/BGM 분류는 컴퓨터의 앱 설정에 저장됩니다. **검색 결과 JSON**으로 옮겨 볼 수 있습니다.

## 검증

~~~sh
cargo test --locked --manifest-path desktop/Cargo.toml
cargo run --locked --manifest-path desktop/Cargo.toml -- --workspace /path/to/UnityProject --list
cargo run --locked --manifest-path desktop/Cargo.toml -- --workspace /path/to/UnityProject --smoke-gui
~~~

--list는 창 없이 카탈로그를 확인합니다. --smoke-gui는 실제 창을 열어 카탈로그 렌더링을 확인하고 종료하므로
디스플레이가 필요합니다. 자동 테스트는 임시 Unity 프로젝트를 만들어 egui 프레임을 생성하는 검증, 파티클/룩 계산,
오디오 DSP·파일 이관을 포함합니다. 헤드리스 프레임 테스트는 실제 디스플레이·오디오 장치 검증을 대신하지 않습니다.
