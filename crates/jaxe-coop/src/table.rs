//! Co-op's own address table (`data/addresses.tsv`), and how a native is
//! found in the title's code.
//!
//! the title's script natives have no name hashes. A native's handler is
//! `fn(&mut NativeContext)`; it opens with `cmp dword [rcx+10h], 0` (the
//! argument count) and a `js` to a cold block that, for a negative count,
//! writes the handler's own 64-bit id with `mov r64, imm64`. So an address
//! from the table is checked by reading the id back out of the code there,
//! and a native that is not where the table says is found by its id in the
//! image's function table. (The method is ViceHook's, MIT.)

use std::collections::HashMap;

/// The table built into the crate.
pub const BUILT_IN: &str = include_str!("../data/addresses.tsv");

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    /// First 16 hex digits of the BLAKE3 of the build the addresses are for.
    pub build: String,
    /// Name to (id, RVA).
    pub natives: HashMap<String, (u64, u32)>,
    /// Name to RVA.
    pub functions: HashMap<String, u32>,
}

fn hex(text: &str) -> Option<u64> {
    u64::from_str_radix(
        text.trim()
            .strip_prefix("0x")
            .or_else(|| text.trim().strip_prefix("0X"))?,
        16,
    )
    .ok()
}

impl Table {
    /// Parses a table; an error names the line.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut table = Self::default();
        for (number, line) in text.lines().enumerate() {
            let line = line.trim_end();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let fields: Vec<&str> = line.split('\t').collect();
            let bad = || format!("line {}: {line:?}", number + 1);
            match fields.as_slice() {
                ["build", hash] => table.build = hash.trim().to_ascii_lowercase(),
                ["native", name, id, rva] => {
                    let id = hex(id).ok_or_else(bad)?;
                    let rva = hex(rva)
                        .and_then(|v| u32::try_from(v).ok())
                        .ok_or_else(bad)?;
                    table.natives.insert((*name).to_owned(), (id, rva));
                }
                ["fn", name, rva] => {
                    let rva = hex(rva)
                        .and_then(|v| u32::try_from(v).ok())
                        .ok_or_else(bad)?;
                    table.functions.insert((*name).to_owned(), rva);
                }
                _ => return Err(bad()),
            }
        }
        if table.build.is_empty() {
            return Err("no build line".into());
        }
        Ok(table)
    }
}

/// The title's code, as mapped: `bytes` starts at RVA `rva`.
#[derive(Clone, Copy)]
pub struct Code<'a> {
    pub rva: u32,
    pub bytes: &'a [u8],
}

impl<'a> Code<'a> {
    fn at(&self, rva: u32, len: usize) -> Option<&'a [u8]> {
        let start = rva.checked_sub(self.rva)? as usize;
        self.bytes.get(start..start.checked_add(len)?)
    }
}

/// The id the native handler at `rva` holds, if the code there is one.
/// `limit` is the handler's length where known.
pub fn native_id_at(code: Code<'_>, rva: u32, limit: Option<u32>) -> Option<u64> {
    let len = limit.unwrap_or(0x50).min(0x50) as usize;
    let head = code.at(rva, len)?;
    let cmp = head
        .windows(4)
        .position(|w| w == [0x83, 0x79, 0x10, 0x00])?;
    let mut target = None;
    for k in cmp + 4..(cmp + 16).min(head.len().saturating_sub(6)) {
        if head[k] == 0x78 {
            target = Some(i64::from(rva) + k as i64 + 2 + i64::from(head[k + 1] as i8));
            break;
        }
        if head[k] == 0x0F && head[k + 1] == 0x88 {
            let rel = i32::from_le_bytes([head[k + 2], head[k + 3], head[k + 4], head[k + 5]]);
            target = Some(i64::from(rva) + k as i64 + 6 + i64::from(rel));
            break;
        }
    }
    let cold = code.at(u32::try_from(target?).ok()?, 24)?;
    (0..14).find_map(|k| {
        let mov = matches!(cold[k], 0x48 | 0x49) && (0xB8..=0xBF).contains(&cold[k + 1]);
        mov.then(|| u64::from_le_bytes(cold[k + 2..k + 10].try_into().unwrap_or([0; 8])))
    })
}

/// Every native handler in the image: id to RVA, from its function table
/// (`pdata`: 12-byte entries of begin, end, unwind). An id found twice is
/// left out.
pub fn scan(code: Code<'_>, pdata: &[u8]) -> HashMap<u64, u32> {
    let mut found: HashMap<u64, u32> = HashMap::new();
    let mut twice = Vec::new();
    for entry in pdata.chunks_exact(12) {
        let begin = u32::from_le_bytes([entry[0], entry[1], entry[2], entry[3]]);
        let end = u32::from_le_bytes([entry[4], entry[5], entry[6], entry[7]]);
        if end <= begin || end - begin < 0x10 {
            continue;
        }
        if let Some(id) = native_id_at(code, begin, Some(end - begin))
            && found.insert(id, begin).is_some()
        {
            twice.push(id);
        }
    }
    for id in twice {
        found.remove(&id);
    }
    found
}

/// Whether `rva` starts a function of the image's function table (sorted by start).
pub fn is_function_start(pdata: &[u8], rva: u32) -> bool {
    let count = pdata.len() / 12;
    let begin = |i: usize| {
        u32::from_le_bytes([
            pdata[i * 12],
            pdata[i * 12 + 1],
            pdata[i * 12 + 2],
            pdata[i * 12 + 3],
        ])
    };
    let (mut lo, mut hi) = (0, count);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if begin(mid) < rva {
            lo = mid + 1
        } else {
            hi = mid
        }
    }
    lo < count && begin(lo) == rva
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A handler shaped as the title's are, `len` bytes long, holding `id`.
    pub(crate) fn handler(id: u64, long_jump: bool) -> Vec<u8> {
        // push rsi; push rdi; push rbx; sub rsp,30h; cmp dword [rcx+10h],0; mov rsi,rcx
        let mut c = vec![
            0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x30, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xCE,
        ];
        let body = [0x90u8; 20];
        if long_jump {
            c.extend([0x0F, 0x88]);
            c.extend((body.len() as i32 + 1).to_le_bytes());
        } else {
            c.extend([0x78, body.len() as u8 + 1]);
        }
        c.extend(body);
        c.push(0xC3);
        // mov rax,[rsi]; mov rcx, id; mov [rax],rcx; jmp back
        c.extend([0x48, 0x8B, 0x06, 0x48, 0xB9]);
        c.extend(id.to_le_bytes());
        c.extend([0x48, 0x89, 0x08, 0xEB, 0x00]);
        c.resize(0x60, 0xCC);
        c
    }

    #[test]
    fn the_built_in_table_parses_and_is_for_build_1_0_2_1() {
        let table = Table::parse(BUILT_IN).unwrap();
        assert_eq!(table.build, "b99f876b74d4a77f");
        assert_eq!(
            table.natives["PLAYER_PED_ID"],
            (0x6471_F11F_F69D_8A77, 0x450_4480)
        );
        assert_eq!(table.functions["pin_object"], 0x381_A110);
        assert!(table.natives.len() >= 30);
        // No id and no address twice.
        let mut ids: Vec<u64> = table.natives.values().map(|v| v.0).collect();
        let mut rvas: Vec<u32> = table.natives.values().map(|v| v.1).collect();
        ids.sort_unstable();
        rvas.sort_unstable();
        ids.dedup();
        rvas.dedup();
        assert_eq!(
            (ids.len(), rvas.len()),
            (table.natives.len(), table.natives.len())
        );
    }

    #[test]
    fn a_bad_line_is_named() {
        assert_eq!(
            Table::parse("build\tabc\nnative\tX\tnothex\t0x10"),
            Err("line 2: \"native\\tX\\tnothex\\t0x10\"".into())
        );
        assert_eq!(
            Table::parse("# only a comment\n"),
            Err("no build line".into())
        );
    }

    #[test]
    fn a_handlers_id_is_read_from_its_code() {
        for long_jump in [false, true] {
            let mut bytes = vec![0xCC; 0x40];
            bytes.extend(handler(0x1122_3344_5566_7788, long_jump));
            let code = Code {
                rva: 0x1000,
                bytes: &bytes,
            };
            assert_eq!(
                native_id_at(code, 0x1040, None),
                Some(0x1122_3344_5566_7788)
            );
            assert_eq!(native_id_at(code, 0x1000, None), None);
            assert_eq!(native_id_at(code, 0x0FF0, None), None, "before the code");
            assert_eq!(native_id_at(code, 0x1090, None), None, "past its end");
        }
    }

    #[test]
    fn the_scan_finds_each_handler_once() {
        let mut bytes = Vec::new();
        let mut pdata = Vec::new();
        for (i, id) in [10u64, 20, 30, 30].into_iter().enumerate() {
            let begin = 0x1000 + bytes.len() as u32;
            bytes.extend(handler(id, i % 2 == 0));
            pdata.extend(begin.to_le_bytes());
            pdata.extend((begin + 0x60).to_le_bytes());
            pdata.extend(0u32.to_le_bytes());
        }
        assert!(is_function_start(&pdata, 0x1000) && is_function_start(&pdata, 0x1120));
        assert!(
            !is_function_start(&pdata, 0x1001)
                && !is_function_start(&pdata, 0x2000)
                && !is_function_start(&pdata, 0)
        );
        // A function that is not a handler, and a function too short to be one.
        pdata.extend(
            [0x1000u32 + 0x20, 0x1000 + 0x40, 0]
                .iter()
                .flat_map(|v| v.to_le_bytes()),
        );
        pdata.extend([0x1000u32, 0x1008, 0].iter().flat_map(|v| v.to_le_bytes()));
        let found = scan(
            Code {
                rva: 0x1000,
                bytes: &bytes,
            },
            &pdata,
        );
        assert_eq!(found.len(), 2, "{found:?}");
        assert_eq!(found[&10], 0x1000);
        assert_eq!(found[&20], 0x1060);
        assert!(
            !found.contains_key(&30),
            "an id held by two handlers binds to neither"
        );
    }
}
