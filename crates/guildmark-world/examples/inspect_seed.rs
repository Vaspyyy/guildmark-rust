//! Prints deterministic `WorldgenVersion::V2` spawn, regions, and nearby landmarks for any seed.
//!
//! Usage: `cargo run --release -p guildmark-world --example inspect_seed -- 12345678`

use guildmark_world::{GuildmarkWorld, WorldgenVersion};

fn main() {
    let seed: i64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(12_345_678);

    let world = GuildmarkWorld::new(WorldgenVersion::V2, seed);
    let (sx, sy, sz) = world.find_spawn_position();
    let spawn_col = world.sample_column(sx, sz);
    println!(
        "Seed {seed} (V2): spawn=({sx}, {sy}, {sz}) region={:?} tier={:?}",
        spawn_col.region.kind, spawn_col.region.tier
    );

    let near = world.nearby_landmarks(sx, sz);
    if let Some(c) = near.nearest_capital {
        let d = ((c.x - sx) as f64).hypot((c.z - sz) as f64);
        println!(
            "  Capital:  ({}, {}, {}) keep_y={} harbour={:?} dist={d:.0}m",
            c.x, c.base_y, c.z, c.keep_y, c.harbour
        );
    }
    if let Some(v) = near.nearest_village {
        let d = ((v.x - sx) as f64).hypot((v.z - sz) as f64);
        println!(
            "  Village:  ({}, {}, {}) starter={} dist={d:.0}m",
            v.x, v.base_y, v.z, v.is_starter
        );
    }
    if let Some(wf) = near.nearest_wardfire {
        let d = ((wf.x - sx) as f64).hypot((wf.z - sz) as f64);
        println!("  Wardfire: ({}, {}, {}) dist={d:.0}m", wf.x, wf.base_y, wf.z);
    }
    if let Some(w) = near.nearest_wonder {
        let d = ((w.x - sx) as f64).hypot((w.z - sz) as f64);
        println!(
            "  Wonder#{}: ({}, {}, {}) dist={d:.0}m",
            w.wonder_id, w.x, w.base_y, w.z
        );
    }

    println!("Golden sample coordinates (V2, seed={seed}):");
    for &(x, z) in &[
        (0, 0),
        (-48, -48),
        (500, 500),
        (1800, 1200),
        (-2400, 1800),
        (3600, -2800),
    ] {
        let c = world.sample_column(x, z);
        println!(
            "  ({x:5}, {z:5}) -> y={:4} tier={:?} region={:?} landmark={:?}",
            c.rtf.surface_y, c.region.tier, c.region.kind, c.landmark
        );
    }
}
