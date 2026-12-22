use super::catalog::{Catalog, Key};
use super::receipts::checksum;
use jaxe_shader::{LiteralSamplerSlot, dependencies};
use rusqlite::params;
use std::sync::atomic::Ordering;
use std::time::Instant;

thread_local! {
    static PREVIOUS: std::cell::Cell<Option<Box<jaxe_shader::spirv::Decoded>>> = const { std::cell::Cell::new(None) };
}

const MAX_MODULE: usize = 128 << 20;

pub(in crate::d3d12x) struct Module {
    pub words: Vec<u32>,
    pub proof: Option<Key>,
    pub literal_samplers: Vec<LiteralSamplerSlot>,
}

impl Module {
    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(4 + self.words.len() * 4 + self.literal_samplers.len() * 21);
        bytes.extend_from_slice(&(self.words.len() as u32).to_le_bytes());
        for word in &self.words {
            bytes.extend_from_slice(&word.to_le_bytes());
        }
        for slot in &self.literal_samplers {
            for word in slot.ssharp {
                bytes.extend_from_slice(&word.to_le_bytes());
            }
            bytes.extend_from_slice(&(slot.word_offset as u32).to_le_bytes());
            bytes.push(u8::from(slot.compare));
        }
        bytes
    }

    fn decode(bytes: &[u8], proof: Key) -> Option<Self> {
        let (len, bytes) = bytes.split_first_chunk::<4>()?;
        let (words, slots) = bytes.split_at_checked(u32::from_le_bytes(*len) as usize * 4)?;
        let words: Vec<_> = words
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(u32::from_le_bytes)
            .collect();
        let (slots, tail) = slots.as_chunks::<21>();
        if words.len() < 5 || words[0] != 0x07230203 || !tail.is_empty() || slots.len() > words.len() {
            return None;
        }
        let mut literal_samplers = Vec::with_capacity(slots.len());
        for record in slots {
            let word = |i: usize| u32::from_le_bytes(record[4 * i..4 * i + 4].try_into().unwrap());
            let word_offset = word(4) as usize;
            if word_offset >= words.len() || record[20] > 1 {
                return None;
            }
            literal_samplers.push(LiteralSamplerSlot {
                ssharp: std::array::from_fn(word),
                compare: record[20] != 0,
                word_offset,
            });
        }
        Some(Self {
            proof: Some(proof),
            words,
            literal_samplers,
        })
    }

    pub(in crate::d3d12x) fn translate(
        catalog: Option<&Catalog>,
        recipe: &Key,
        shader: &super::super::backend::Recipe<'_>,
    ) -> Result<Self, String> {
        let _claim = catalog.and_then(|c| c.claim("translation", recipe));
        if let Some(hit) = catalog.and_then(|c| c.read_translation(recipe)) {
            return Ok(hit);
        }
        let start = Instant::now();
        let mut previous = PREVIOUS.take();
        let (result, trace) = dependencies::trace(|| shader.compile(&mut previous));
        PREVIOUS.set(previous);
        let compiled = result?;
        let module = Self {
            proof: catalog.and_then(|c| c.retain(&trace)),
            words: compiled.words,
            literal_samplers: compiled.literal_samplers,
        };
        if let Some(c) = catalog {
            c.translated.fetch_add(1, Ordering::Relaxed);
            let cost = start.elapsed().as_micros() as u64;
            if let Some(signature) = module.proof
                && let Err(why) = c.write_translation(recipe, &signature, &module, cost)
            {
                tracing::debug!(%why,"translation not retained");
            }
        }
        Ok(module)
    }
}

impl Catalog {
    fn lookup_translation(&self, recipe: &Key) -> Option<(Module, u64, Key)> {
        let (digest, cost, sig): (Key, u64, Key) = self.access(|db| {
            let mut query = db.prepare_cached(
                "SELECT paths,signature,digest,cost FROM translations WHERE recipe=? ORDER BY used DESC",
            )?;
            let mut rows = query.query([recipe])?;
            while let Some(row) = rows.next()? {
                let sig = row.get(1)?;
                let digest = row.get(2)?;
                if self.accepts(&sig) && row.get::<_, i64>(0)? == checksum(recipe, &sig, &digest) {
                    return Ok(Some((digest, row.get::<_, i64>(3)? as u64, sig)));
                }
            }
            Ok(None)
        })??;
        let path = self.module_path(&digest);
        if path.metadata().ok()?.len() > MAX_MODULE as u64 {
            return None;
        }
        let compressed = std::fs::read(path).ok()?;
        let size = usize::try_from(zstd::zstd_safe::get_frame_content_size(&compressed).ok()??).ok()?;
        if size > MAX_MODULE {
            return None;
        }
        let bytes = zstd::bulk::decompress(&compressed, size).ok()?;
        if blake3::hash(&bytes).as_bytes() != &digest {
            return None;
        }
        Some((Module::decode(&bytes, sig)?, cost, sig))
    }

    pub(in crate::d3d12x) fn translation_shape(&self, recipe: &Key) -> Option<jaxe_shader::SpirvShape> {
        let (mut module, _, _) = self.lookup_translation(recipe)?;
        super::super::backend::bind_literals(&mut module.words, &module.literal_samplers, |_, _| {});
        Some(jaxe_shader::spirv_shape(&module.words))
    }

    fn read_translation(&self, recipe: &Key) -> Option<Module> {
        let (module, cost, sig) = self.lookup_translation(recipe)?;
        self.restored.fetch_add(1, Ordering::Relaxed);
        self.saved_us.fetch_add(cost, Ordering::Relaxed);
        self.access(|db| {
            db.prepare_cached("UPDATE translations SET uses=uses+1,used=unixepoch() WHERE recipe=? AND signature=?")?
                .execute(params![recipe, sig])
        });
        Some(module)
    }

    fn write_translation(&self, recipe: &Key, signature: &Key, module: &Module, cost: u64) -> std::io::Result<()> {
        use std::io::Write;
        let bytes = module.encode();
        if bytes.len() > MAX_MODULE {
            return Ok(());
        }
        let digest = *blake3::hash(&bytes).as_bytes();
        let path = self.module_path(&digest);
        let dir = path.parent().unwrap();
        std::fs::create_dir_all(dir)?;
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(&zstd::bulk::compress(&bytes, 1)?)?;
        file.persist(path)?;
        self.access(|db| {
            db.prepare_cached(
                "INSERT OR REPLACE INTO translations(recipe,paths,signature,digest,cost,used)
                 VALUES (?,?,?,?,?,unixepoch())",
            )?
            .execute(params![
                recipe,
                checksum(recipe, signature, &digest),
                signature,
                digest,
                cost as i64
            ])
        });
        Ok(())
    }
}
