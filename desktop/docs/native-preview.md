# Native preview scope

The desktop application does not launch, embed, or invoke Unity. It reads text-serialized Unity content, makes its own preview, and leaves the input files unchanged.

| Area | Runs inside the app | Not equivalent to Unity |
|---|---|---|
| Particle | Seeded emitter preview from supported prefab settings; timeline, curves, color, sprite and blend when available | Unity algorithm/PRNG parity, collisions, sub-emitters, scripted effects and custom renderer modules |
| Shader | Project-I Toon Character/Ghost/Surface variants, diffuse and unlit, with live material controls, outlines, checker triplanar preview, rim and transparency | Arbitrary ShaderLab/HLSL/Shader Graph compilation, script-driven keywords, actual URP texture sampling on the test geometry |
| Lighting | Directional, point and spot lights, hierarchical transforms, ambient gradient and test-geometry shadowing | Shadows against gameplay geometry, physical unit equivalence |
| Post effects | Shared linear HDR preview with Bloom, post exposure, contrast, color filter, saturation, vignette and Neutral/ACES-style tonemapping; imports supported overrides from a selected local URP Volume Profile | Unity camera/layer and Volume blending, exact shader/math parity, custom effects, depth of field, motion blur; heavy particle views fall back to the existing native sprite rendering instead of stalling |
| Baked outputs | Read-only inventory of saved Lighting Data, lightmaps, shadow masks, and recognized probe files; PNG/OpenEXR/Radiance atlas thumbnail, with missing Git LFS payload marked | No rebaking, scene mesh/UV2 re-projection, directional or probe lighting applied to gameplay geometry |

In the shader/lighting panel, **Look preset JSON** preserves the desktop preview and exposes it to the native app on re-import. **Unity asset copy** exports validated field edits against the original text with other fields intact; it does not serialize the desktop orbit camera or assign a Unity GUID. This intentionally does not export an auto-translated shader.

Project-I’s particle materials use the URP [Particles Unlit shader](https://github.com/Unity-Technologies/Graphics/blob/master/Packages/com.unity.render-pipelines.universal/Shaders/Particles/ParticlesUnlit.shader.meta); this shader stays unaffected by light changes. For a lighting comparison, use the Toon Character/Diffuse look or a material using URP [Particles Lit](https://github.com/Unity-Technologies/Graphics/blob/master/Packages/com.unity.render-pipelines.universal/Shaders/Particles/ParticlesLit.shader.meta). Lighting previews use supported lights from the selected local scene, not the gameplay scene’s geometry.


### Using the new previews

Select a local **Volume Profile** in Lighting to load supported enabled overrides, then open **URP 후처리** in Lighting, Shader or VFX. A neutral profile can look unchanged; use **Bloom 샘플** to exercise a nonzero configuration. The preview settings are shared between tabs and can be saved as **Look preset JSON**. Changes are local preview settings, not edits to the source Volume Profile. HDR here refers to the internal linear buffer; the app outputs an SDR preview.

Open **베이크된 조명 · 로컬 원본** in Lighting to find saved outputs under the connected checkout. A selected scene’s explicit Lighting Data GUID and matching scene folder are prioritized when available; the remaining files are shown as project-level outputs. The viewer shows atlas pixels (HDR files use a display-only tone curve). It does not apply binary Lighting Data, UV2, light probes, or scene renderer assignments. For a new bake, generate and save lighting in Unity, and make the result files (and their LFS payloads, if any) available in the original local checkout.
