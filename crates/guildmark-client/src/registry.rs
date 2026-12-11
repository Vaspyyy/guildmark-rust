//! O(1) dense client-side lookup table populated from `guildmark:registry_sync`.

use std::collections::HashMap;

use guildmark_protocol::{RegistryKind, RegistrySyncS2C, RegistryWireEntry};

const FIRST_CUSTOM_ID: u32 = 65_536;

/// Resolved client definition handle stored in a dense O(1) table indexed by `numeric_id - 65536`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientRegistryEntry {
    pub kind: RegistryKind,
    pub numeric_id: u32,
    pub key: String,
    pub effective_key: String,
    pub retired: bool,
}

#[derive(Clone, Debug, Default)]
struct KindTable {
    dense: Vec<Option<ClientRegistryEntry>>,
    by_key: HashMap<String, u32>,
}

impl KindTable {
    fn clear(&mut self) {
        self.dense.clear();
        self.by_key.clear();
    }

    fn insert(&mut self, entry: RegistryWireEntry) {
        let effective_key = if entry.retired {
            placeholder_for(entry.kind).to_owned()
        } else if let Some(ref alias) = entry.alias_target {
            alias.clone()
        } else {
            entry.key.clone()
        };
        let id = entry.numeric_id;
        self.by_key.insert(entry.key.clone(), id);
        if id >= FIRST_CUSTOM_ID {
            let idx = (id - FIRST_CUSTOM_ID) as usize;
            if idx >= self.dense.len() {
                self.dense.resize(idx + 1, None);
            }
            self.dense[idx] = Some(ClientRegistryEntry {
                kind: entry.kind,
                numeric_id: id,
                key: entry.key,
                effective_key,
                retired: entry.retired,
            });
        }
    }

    #[inline]
    fn get_by_id(&self, numeric_id: u32) -> Option<&ClientRegistryEntry> {
        let idx = numeric_id.checked_sub(FIRST_CUSTOM_ID)? as usize;
        self.dense.get(idx)?.as_ref()
    }

    #[inline]
    fn get_id(&self, key: &str) -> Option<u32> {
        self.by_key.get(key).copied()
    }
}

const fn placeholder_for(kind: RegistryKind) -> &'static str {
    match kind {
        RegistryKind::Block => "guildmark:placeholder_block",
        RegistryKind::Item => "guildmark:placeholder_item",
        RegistryKind::Entity => "guildmark:placeholder_entity",
        RegistryKind::Region => "guildmark:heartland",
        RegistryKind::Sound => "guildmark:ui.select",
        RegistryKind::BlockEntity => "guildmark:placeholder_block_entity",
    }
}

/// Complete client-side synced registry mirror across all 6 `RegistryKind` domains.
#[derive(Clone, Debug, Default)]
pub struct ClientRegistry {
    pub synced: bool,
    pub registry_hash: u64,
    pub schema_version: u32,
    pub total_entries: usize,
    blocks: KindTable,
    items: KindTable,
    entities: KindTable,
    regions: KindTable,
    sounds: KindTable,
    block_entities: KindTable,
}

impl ClientRegistry {
    /// Replaces the client registry mirror with an authoritative `RegistrySyncS2C` payload.
    pub fn apply_sync(&mut self, sync: RegistrySyncS2C) {
        self.blocks.clear();
        self.items.clear();
        self.entities.clear();
        self.regions.clear();
        self.sounds.clear();
        self.block_entities.clear();

        self.registry_hash = sync.registry_hash;
        self.schema_version = sync.schema_version;
        self.total_entries = sync.entries.len();
        self.synced = true;

        for entry in sync.entries {
            self.table_mut(entry.kind).insert(entry);
        }
    }

    /// O(1) wire ID -> client entry lookup.
    #[inline]
    #[must_use]
    pub fn lookup_id(&self, kind: RegistryKind, numeric_id: u32) -> Option<&ClientRegistryEntry> {
        self.table(kind).get_by_id(numeric_id)
    }

    /// Namespaced key -> per-world wire numeric ID lookup.
    #[inline]
    #[must_use]
    pub fn lookup_key(&self, kind: RegistryKind, key: &str) -> Option<u32> {
        self.table(kind).get_id(key)
    }

    const fn table(&self, kind: RegistryKind) -> &KindTable {
        match kind {
            RegistryKind::Block => &self.blocks,
            RegistryKind::Item => &self.items,
            RegistryKind::Entity => &self.entities,
            RegistryKind::Region => &self.regions,
            RegistryKind::Sound => &self.sounds,
            RegistryKind::BlockEntity => &self.block_entities,
        }
    }

    const fn table_mut(&mut self, kind: RegistryKind) -> &mut KindTable {
        match kind {
            RegistryKind::Block => &mut self.blocks,
            RegistryKind::Item => &mut self.items,
            RegistryKind::Entity => &mut self.entities,
            RegistryKind::Region => &mut self.regions,
            RegistryKind::Sound => &mut self.sounds,
            RegistryKind::BlockEntity => &mut self.block_entities,
        }
    }
}
