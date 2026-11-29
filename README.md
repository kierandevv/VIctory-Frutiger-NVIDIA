# VIctory-Frutiger-NVIDIA

A fork of [VIctory](https://github.com/Marvisak/VIctory), a compatibility layer
that runs an Xbox Series title natively on Windows: the console's Direct3D 12.X
calls are translated to the PC's Direct3D 12, the console's RDNA 2 shaders are
recompiled to DXIL, and the system services the title expects are provided by
the layer, all from files you supply.

This fork is built on
[trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)
and aims at **GeForce RTX cards**: a correct picture first, then raw frame rate
(measured with frame generation off).

> **No game files here.** This repository holds no game code, data or assets,
> and nothing from the Xbox GDK. You need your own copy of the game, dumped from
> your own console. The project is not affiliated with or endorsed by the game's
> developer or publisher, nor by Microsoft.

## Status

Tested on an RTX 5080, a Ryzen 7 9800X3D (SMT on) and 32 GB of RAM, Series X
profile, 2560x1440 with DLSS Quality, frame generation off (2026-11-29).

| | |
| --- | --- |
| Quiet scenes, indoors | 24-30 fps |
| Busy streets, driving | 18-20 fps |
| What limits it | The CPU thread that prepares each frame for the card (35-40 ms in busy streets); the card is about half busy |
| Memory | About 24 GB for the game; 32 GB of RAM pages heavily, 64 GB is recommended |

**Known issues**

- Some vehicles can still show one flat colour (black, or green with the
  default card steps settings); see the settings below.
- Glass doors, windows and some bed covers look hazy indoors (no ray tracing).
- Dust particles indoors are blue instead of greyish white.
- Some shimmering on objects, and occasional flickers.
- The title can crash while driving (its own crash reporter).

## What this fork adds

On top of VIctory-NVIDIA (its `main` at 8fc22547):

- **Frame card** (`VICTORY_FPS_CARD=1`, F2): frame rate, a frame-time graph,
  how busy the card is, the submitting thread's time, video memory, frame
  generation and draws, drawn into the picture.
- **Reflections without ray tracing.** Every reflection ray misses without
  ray tracing, so smooth floors, counters and lamp shades indoors showed a
  speckled blue-white sky. The title's reflection resolves are capped to the
  light around (`VICTORY_REFLECT_CAP`), and the glass layer's sky fallback is
  bounded.
- **Card steps that read what the title writes late.** The title writes some
  constant buffers again after it sends the work that reads them. Values read
  too early gave green distant trees and green vehicles. Places written late
  are learned and wait (`VICTORY_CARD_STEPS_LEARN=1`), and texture-upload
  staging can stay on the CPU (`VICTORY_CARD_BUFFER_FILLS=0`).
- **Texture slots past the driver's limit.** NVIDIA caps a view heap at
  1,000,000 slots and the title uses 1,245,184. Slots past the cap are
  remapped through a pool instead of reading nothing (`VICTORY_VIEW_REMAP=0`
  turns it off).
- **Light in dark places**: a floor for the light estimate
  (`VICTORY_AMBIENT_LEAST`), a second bounce option (`VICTORY_AMBIENT_SECOND`),
  and a scrub of off-colour light (`VICTORY_AMBIENT_CHROMA_SCRUB`).
- **Shaders**: the paired wave64 form for wave64 programs (`VICTORY_WAVE_PAIRS`),
  water tile slots on 32-lane waves, and fixes ported from ReVIctory.
- **Frame generation**: it does not generate while another program's window is
  in front, and restarts if it stops generating.
- **Memory**: a smaller staging pool, and a used-only shader preload
  (`VICTORY_PRELOAD_USED=1`).

## Quick start

You need Windows 10 or 11 (x64), a CPU with AVX2, 32 GB of RAM (64 GB
recommended), an SSD, a GeForce RTX card with a recent driver,
[Rust](https://rustup.rs) (the toolchain is pinned), the Visual Studio Build
Tools with "Desktop development with C++", and your own dump of the title's
Xbox Series build v1.0.2.1 (the folder with `game_scarlett_master.exe`).

```powershell
git clone https://github.com/kierandevv/VIctory-Frutiger-NVIDIA
cd VIctory-Frutiger-NVIDIA
copy victory.example.toml victory.toml      # then set game_dir to your dump's folder
.\Get-NVIDIA-DLSS.cmd                        # once: NVIDIA's DLSS files from NVIDIA's GitHub, about 70 MB
cargo build --release --locked -p victory
.\target\release\victory.exe play "D:\Games\MyDump\game_scarlett_master.exe"
```

The first start of a new build translates shaders as they are needed and
restarts itself once. `victory.exe play --preload <exe>` makes them all before
the game starts instead. F1 opens the settings menu.

### Recommended settings

Put these in `%LOCALAPPDATA%\victory\victory-settings.txt`. The F1 menu saves
its own settings to the same file; the lines below go over the defaults at
every start.

```text
VICTORY_FPS_CARD=1
VICTORY_FAULT_UNLOCKED=1
VICTORY_MENU_FRAMEGEN=0
VICTORY_DLSS_PRESET=m
VICTORY_REFLECT_CAP=0.05
VICTORY_AMBIENT_SECOND=1
VICTORY_AMBIENT_LEAST=0.1
VICTORY_AMBIENT_CHROMA_SCRUB=1
VICTORY_AMBIENT_SPECULAR_ALPHA=bound:1
VICTORY_AMBIENT_SPECULAR_NO_DEPTH=1
VICTORY_WATER_LIGHT=1
VICTORY_CARD_STEPS=2
VICTORY_CARD_STEPS_LEARN=1
VICTORY_CARD_BUFFER_FILLS=0
VICTORY_PRELOAD_USED=1
```

Logs go to `%LOCALAPPDATA%\victory\logs`, saves to
`%LOCALAPPDATA%\victory\data`. When reporting a problem, attach the newest play
log and `%LOCALAPPDATA%\victory\data\7952987A\crashes.log`, and say which card
you have.

## More documentation

- [docs/README-VIctory-NVIDIA.md](docs/README-VIctory-NVIDIA.md): the README of
  VIctory-NVIDIA, this fork's base: the release download, frame generation on
  each card, the play script's options, and all of its switches.
- [docs/README-foxhound.md](docs/README-foxhound.md): foxhound's README.
- [docs/architecture.md](docs/architecture.md): the layer's parts.
- [docs/findings.md](docs/findings.md): measurements behind the choices.
- [docs/dlss.md](docs/dlss.md): DLSS and frame generation.
- [docs/fork-ray-tracing.md](docs/fork-ray-tracing.md): the title's ray tracing
  and the light estimate.
- [docs/windows-memory.md](docs/windows-memory.md): memory troubleshooting.
- [docs/asset-policy.md](docs/asset-policy.md): what may and may not be in this
  repository.

## Contributors

- **[kierandevv](https://github.com/kierandevv)**: this fork. Testing on the
  RTX 5080, the findings in game, and what to fix next.
- **Claude** ([Claude Code](https://claude.com/claude-code) by Anthropic): the
  code of this fork's changes, the measurements and the ports.

## Credits

A tree of other people's work with a little on top. This repository starts
from VIctory-NVIDIA at 8fc22547 in one commit; the history before it, with
every author, is in VIctory-NVIDIA.

- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and its
  contributors: the loader, the runtime services, the Direct3D 12 back end and
  the shader recompiler.
- **[trustno1-coder/VIctory-NVIDIA](https://github.com/trustno1-coder/VIctory-NVIDIA)**
  by trustno1-coder and its contributors: the base of this fork.
- **[foxhound](https://github.com/readmet3xt-lab/foxhound)** by
  readmet3xt-lab, VIctory-NVIDIA's base, and through it
  **[fxceless/victory-fork](https://github.com/fxceless/victory-fork)**,
  **[avatarmanz/VIctory-7900XTX](https://github.com/avatarmanz/VIctory-7900XTX)**,
  **[codec-d/cool_fox](https://github.com/codec-d/cool_fox)**,
  **[DexNom/VIctory](https://github.com/DexNom/VIctory)**,
  **[Belobug/VIctory-Belobug-AMD](https://github.com/Belobug/VIctory-Belobug-AMD)**
  and the others foxhound's README names.
- **[ReTerryDavis/ReVIctory](https://github.com/ReTerryDavis/ReVIctory)** by
  ReTerryDavis: many fixes ported from it (indirect mesh records, geometry
  programs as geometry shaders, large mesh programs split into host groups,
  saturating float conversions and other ALU fixes, sampler mirror-once modes,
  texture layouts, pipeline stream subobjects, cache-only pipeline syncs), and
  the reflection stand-in that the reflection caps follow (f7126d95).
- Pull requests to VIctory-NVIDIA applied here:
  [#33](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/33) by
  [Ahyildiz](https://github.com/Ahyildiz),
  [#48](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/48) by
  [Vladimir-Human](https://github.com/Vladimir-Human),
  [#63](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/63) by
  [wasonidas](https://github.com/wasonidas),
  [#82](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/82) by
  [vvzxcvv](https://github.com/vvzxcvv),
  [#326](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/326) by
  [wike1701](https://github.com/wike1701),
  [#348](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/348) by
  [grosterr](https://github.com/grosterr),
  [#393](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/393) by
  [tippythetaidum](https://github.com/tippythetaidum) and
  [#475](https://github.com/trustno1-coder/VIctory-NVIDIA/pull/475) by
  [s0ngo73](https://github.com/s0ngo73).
- The card steps' check of constants written after sending (VIctory-NVIDIA
  commit fc0a4836) by [Jrjy3](https://github.com/Jrjy3).
- NVIDIA Streamline, DLSS and Reflex are NVIDIA's; they are loaded at run time
  from a folder you supply, and this repository does not carry them.

## License

GPL-3.0-or-later, as VIctory and its forks. See [LICENSE](LICENSE); the one
file that is not covered is named in
[docs/asset-policy.md](docs/asset-policy.md).
