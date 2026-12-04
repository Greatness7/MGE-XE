# MWSE API contract

The versioned C++ vtable and script opcodes MGE XE exposes to MWSE. This is a cross-repo,
cross-binary interface: MWSE ships on its own schedule against a compiled copy of it, so none of
the hazards below are caught at MGE build time. Both sides are at API version 3; treat `api.h` as
frozen-by-slot (see [Append-only](#append-only)).

Verified against MWSE `963ef8a27c`, 2026-12-04.

## Direction

MGE XE is the provider of the API *object* but the consumer of MWSE's *exports*. MWSE
exports `MGEInterface`, `MWSEGetVM`, `MWSEAddInstruction` (`MWSE/main.cpp`,
`extern "C"`, cdecl). MGE XE `GetProcAddress`es all three off MWSE.dll, allocates
`new api::MGEAPI_ExportVersion()` and passes it to `MGEInterface` in `MWSE_MGEPlugin::init`.

MGE XE loads MWSE.dll from `DllMain` in `d3d8/cpp/main.cpp`, before distant land exists.

## File map

- `mge/api.h`: the live interface, namespace `api`, `supported_api_version = 3`
- `mge/api.cpp`: implementations of `getAPIVersion` and `getMGEVersion`
- `mwse/mgebridge.cpp`: export resolution, opcode registration, 0.9.4a fallback
- `mwse/mwseinstruction.h`: instruction base; hardcoded TES3MACHINE vtable offsets
- MWSE `MWSE/MGEApi.h`: MWSE's copy of the interface, namespace `mge`
- MWSE `MWSE/main.cpp`: `MGEInterface` negotiates the vtable API
- MWSE `MWSE/MGEApiLua.cpp`: `CoreInterface::getVersion` decodes the product version

## Version negotiation

`getAPIVersion()` returns `api::supported_api_version` (3). MWSE accepts API versions
`>= 1` and stores the negotiated value as `mge::apiVersion` for feature gates in `MGEUtilLua.cpp`.

`getMGEVersion()` returns `MGE_MWSE_VERSION`. MWSE's Lua binding subtracts `0x40000`
before decoding the version returned by `mge.getVersion()`. Bumping `MGE_MAJOR_VERSION`
in `mgeversion.h` would shift that reported major version. Keep it at 4 because
`checkDependency` in MWSE's `core/lib/dependencyManagement/types/mge-xe.lua` compares
the reported version with the mod's declared MGE XE dependency.

At startup, MWSE's `DllMain` checks the version resource of `MGEXEgui.exe`. A missing
version or a version below 0.10.0.0 triggers a message box and exits the game.

## Append-only

`MGEAPI` (2 methods) <- `MGEAPIv1` <- `MGEAPIv2` <- `MGEAPIv3`, with
`typedef MGEAPIv3 MGEAPI_ExportVersion` (`api.h`). Each version subclasses the last
and adds only tail slots, so layout is append-only by construction:

- v2 adds `saveScreenshot`, `weatherScatteringSkylightGet/Set`
- v3 adds `nearRenderDistanceGet/Set` and six `shaderGet/Set{Int,Bool,Vector}Array`

Inserting, reordering, or changing the signature of any existing virtual shifts vtable
slots against MWSE's already-compiled copy. Nothing catches it at MGE build time; it
fails as a wrong-function call in a user's game.

## One live declaration

`mge/api.h`, namespace `api`, is the only interface declaration in this tree. A declaration in
namespace `mge` is MWSE's own copy or a stale duplicate of an older ABI, never the live interface.

## Opcodes

`MWSE_MGEPlugin::init` in `mwse/mgebridge.cpp` registers 102 opcodes. They span
`0x3700-0x3777`, `0x3A00-0x3A8D`, `0x3AB0-0x3AB4`, `0x3AC0-0x3AC2`, and
`0x3AE0-0x3AEB`, with gaps and one outlier, `0x3f11` (`mwseSetOwner`).

By handler unit: gmst `0x3A00-01`; entity `0x3A02-09` + `0x3f11`; mwui `0x3A10-11`;
weather `0x3A80-8D`; general `0x3700-05,07`; hud `0x370A-1E` + `0x3AC0-C2`; input
`0x3733-3B`; camera `0x3756-5A`, `0x3768-77`; shader `0x3AB0-B4`; physics `0x3AE0-EB`.

Opcode numbers are a hard compatibility surface. They are the integers baked into
compiled Morrowind script bytecode and, through the save system, into savegames.
Renumbering breaks installed mods and existing saves. Nothing checks this.

## MWSE 0.9.4a fallback is live code

If `MWSEGetVM` and `MWSEAddInstruction` are absent, MGE XE assumes MWSE 0.9.4a and
steals the VM global at `dll+0x595cc` and `AddInstruction` at `dll+0x38950`
in `MWSE_MGEPlugin::init`, substitutes a thiscall shim, then runs `fixMWSE94Problems`,
which reinterprets a breakpoint array at `dll+0x56900` and re-protects nine patch pages.

This is reachable in current builds. It triggers on which MWSE is installed, not on a
build flag. `mwseinstruction.h` additionally carries hardcoded TES3MACHINE vtable offsets
and a target-ref global at `0x7CEBEC`.

## What breaks silently

Every hazard here is an MGE-XE edit read by MWSE's precompiled header, so none of it can
be caught at MGE build time:

- Insert/reorder/re-sign any virtual in v1/v2/v3 -> vtable slot drift.
- Change `DistantLandRenderConfig` layout -> MWSE reads wrong offsets
  (`MGEUtilLua.cpp` binds by member). MGE's own `static_assert` in `api.cpp`
  checks parity with `Configuration.DL` only, not with MWSE.
- Insert into the middle of `RenderFeature` -> the enum indexes `featureToFlagMap`
  positionally in `api.cpp`, so every later feature toggle changes meaning.
- Reorder/remove `MacroFunctions` members -> MWSE binds them by offset.
- Bump `supported_api_version` without adding a real `vN` subclass. MWSE's
  `MGEPostShaders.cpp` casts to `MGEAPIv3` without an `apiVersion` check. The cast works
  because MGE always constructs a full v3.

The reverse direction, MGE newer than MWSE, is safe because v3 is a superset and older
MWSE never touches the new slots. There is no cross-binary layout test anywhere.

## Shadow map resolution

`getDistantLandRenderConfig()` hands out a raw pointer to the whole `Configuration.DL`
struct for native callers. MWSE's Lua binding omits `ShadowResolution`.

`DistantLand::initShadow` uses `ShadowResolution` to allocate the shadow targets and
`initShader` sets their reciprocal resolution. The renderer also reads the field every
frame for the viewport and clip-space quantization. A native write during rendering can
put those calculations out of sync with the allocated textures. Apply resolution changes
with a renderer restart. See [shadows.md](shadows.md).
