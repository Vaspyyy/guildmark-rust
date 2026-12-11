# guildmark-rust

Canonical shared Rust workspace for **Guildmark Fusion** — pinned by exact Git `rev` in both **PunyPumpkin** (`Vaspyyy/Pumpkin`) and **PunyHorizon** (`Vaspyyy/horizon-fork`).

## Crates
- `crates/pumpkin-reterraforged`: Pure-Rust ReTerraForged 0.0.36 engine (`WorldgenVersion::V1` frozen baseline, 1,024-tall Overworld, rivers, climate, hydraulic droplet erosion, geological strata).
- `crates/guildmark-world`: Versioned Guildmark world engine (`WorldgenVersion::V1/V2`), 14 `RegionKind`s, warped radial progression rings, deterministic Capital/Village/Road/Wardfire/World-Wonder macro survey + pre-chunk flattening, `punypumpkin:continental_lod` v2/v3 wire codec, and 256-chunk far-LOD landmark silhouettes.
