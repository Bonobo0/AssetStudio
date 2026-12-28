# Bundled UI fonts

The application embeds these two font files at build time. It does not install a font on the user's system or fetch a font at runtime. macOS continues to prefer its system SF Pro and Apple SD Gothic Neo. The Apple fonts are not redistributed here.

| File | Source | License and processing |
| --- | --- | --- |
| Inter-Regular.ttf | [Inter 4.1 official release](https://github.com/rsms/inter/releases/tag/v4.1), archive entry extras/ttf/Inter-Regular.ttf | [Inter OFL 1.1](Inter-OFL.txt). Original release file, unchanged. |
| NotoSansKR-UI.ttf | [Noto Sans KR in Google Fonts](https://github.com/google/fonts/tree/4efc2774c63917927efe769ca845def6bd6debae/ofl/notosanskr), pinned commit 4efc2774c63917927efe769ca845def6bd6debae | [Noto Sans KR OFL 1.1](NotoSansKR-OFL.txt). Regular weight (400), frozen from the variable font; renamed to **Media Studio Korean** and subset with FontTools 4.61.1. Covers all 11,172 precomposed Hangul syllables, Hangul Jamo, Latin and common punctuation. Not a full Hanja/CJK font. |

The Noto derivative uses the following Unicode ranges; no outlines were redesigned:
```
0020–024F, 0300–036F, 1100–11FF, 2000–206F, 20A0–20CF,
3000–303F, 3130–318F, A960–A97F, AC00–D7A3, D7B0–D7FF, FF00–FFEF
```

SHA-256:
- Inter-Regular.ttf: 40d692fce188e4471e2b3cba937be967878f631ad3ebbbdcd587687c7ebe0c82
- NotoSansKR-UI.ttf: fcfc61f38a598a7469c3807dacead27f927932f2eb8a042d9b72777c5bb023ad
