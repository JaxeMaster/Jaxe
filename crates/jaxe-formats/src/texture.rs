//! Texture layouts of the console GPU (RDNA2, GFX10.3): a texture's size and
//! alignment, where each mip and array slice starts, the address of each
//! element, and copies between tiled memory and linear rows.
//!
//! Units: an element is a texel, or a 4x4 block of a block-compressed
//! format. Mips of one array slice (or one depth slab of a thick 3D texture)
//! are stored together, smallest first: the mip tail (the small mips sharing
//! one block) at offset 0, mip 0 last.
//!
//! The algorithm follows AMD's address library (addrlib), as shipped in Mesa
//! under `src/amd/addrlib`: block dimensions, mip placement and mip tails
//! from `gfx10addrlib.cpp` and `addrlib2.cpp`
//! (`ComputeSurfaceInfoMacroTiled`, `ComputeThinBlockDimension`,
//! `GetMipTailDim`, `GetMaxNumMipsInTail`, `HwlComputeSurfaceInfoLinear`,
//! `ComputeSurfaceAddrFromCoordMacroTiled`), and the 256-byte micro tile
//! patterns in `MICRO` from `gfx10SwizzlePattern.h` (the RB+ tables, as on
//! RDNA2). addrlib carries this notice:
//!
//! Copyright (C) 2007-2026 Advanced Micro Devices, Inc. All rights reserved.
//! SPDX-License-Identifier: MIT
//!
//! Permission is hereby granted, free of charge, to any person obtaining a
//! copy of this software and associated documentation files (the
//! "Software"), to deal in the Software without restriction, including
//! without limitation the rights to use, copy, modify, merge, publish,
//! distribute, sublicense, and/or sell copies of the Software, and to permit
//! persons to whom the Software is furnished to do so, subject to the
//! following conditions: the above copyright notice and this permission
//! notice shall be included in all copies or substantial portions of the
//! Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
//! EXPRESS OR IMPLIED.

use std::sync::OnceLock;

#[cfg(target_arch = "x86_64")]
mod avx2;

#[cfg(any(target_arch = "x86_64", test))]
fn fast_detile_from(setting: Option<&std::ffi::OsStr>, has_avx2: bool) -> bool {
    has_avx2 && setting.is_none_or(|v| v != "0")
}

#[cfg(target_arch = "x86_64")]
fn fast_detile_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        fast_detile_from(
            std::env::var_os("JAXE_FAST_DETILE").as_deref(),
            std::arch::is_x86_feature_detected!("avx2"),
        )
    })
}

#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
enum MicroTileKernel {
    S4x4_16B,
    D4x4_16B,
    D8x4_8B,
    S8x8_4B,
    D8x8_4B,
    S16x16_1B,
}

#[cfg(target_arch = "x86_64")]
impl MicroTileKernel {
    fn pick(kind: usize, element_bytes: u32) -> Option<(Self, u32, u32)> {
        Some(match (element_bytes, kind) {
            (16, 0) => (Self::S4x4_16B, 4, 4),
            (16, 1) => (Self::D4x4_16B, 4, 4),
            (8, 0) => (Self::S4x4_16B, 8, 4),
            (8, 1) => (Self::D8x4_8B, 8, 4),
            (4, 0) => (Self::S8x8_4B, 8, 8),
            (4, 1) => (Self::D8x8_4B, 8, 8),
            (2, 0 | 1) => (Self::S8x8_4B, 16, 8),
            (1, 0) => (Self::S16x16_1B, 16, 16),
            _ => return None,
        })
    }
}

struct ValidatedRegion<'a> {
    m: &'a Mip,
    first: u32,
    depth: u32,
    n: usize,
}

/// A swizzle mode, by its hardware number (addrlib's `ADDR_SW_*` order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Swizzle(pub u32);

impl Swizzle {
    pub const LINEAR: Swizzle = Swizzle(0);
    pub const SW_256B_S: Swizzle = Swizzle(1);
    pub const SW_256B_D: Swizzle = Swizzle(2);
    pub const SW_4KB_S: Swizzle = Swizzle(5);
    pub const SW_4KB_D: Swizzle = Swizzle(6);
    pub const SW_64KB_S: Swizzle = Swizzle(9);
    pub const SW_64KB_D: Swizzle = Swizzle(10);
    pub const SW_64KB_S_T: Swizzle = Swizzle(17);
    pub const SW_64KB_D_T: Swizzle = Swizzle(18);
    pub const SW_4KB_S_X: Swizzle = Swizzle(21);
    pub const SW_4KB_D_X: Swizzle = Swizzle(22);
    pub const SW_4KB_R_X: Swizzle = Swizzle(23);
    pub const SW_64KB_Z_X: Swizzle = Swizzle(24);
    pub const SW_64KB_S_X: Swizzle = Swizzle(25);
    pub const SW_64KB_D_X: Swizzle = Swizzle(26);
    pub const SW_64KB_R_X: Swizzle = Swizzle(27);

    /// log2 of the block size in bytes (0 for linear); `None` for modes
    /// GFX10 does not have.
    pub fn block_log2(self) -> Option<u32> {
        Some(match self.0 {
            0 => 0,
            1 | 2 => 8,
            5 | 6 | 21..=23 => 12,
            9 | 10 | 17 | 18 | 24..=27 => 16,
            _ => return None,
        })
    }

    fn standard(self) -> bool {
        matches!(self.0, 1 | 5 | 9 | 17 | 21 | 25)
    }

    fn display(self) -> bool {
        matches!(self.0, 2 | 6 | 10 | 18 | 22 | 26)
    }

    fn z_order(self) -> bool {
        self.0 == 24
    }

    /// Pipe and bank XOR modes (`_T`, `_X`): their addresses depend on the
    /// GPU's pipe configuration.
    pub fn xor(self) -> bool {
        self.0 >= 16
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dimension {
    Tex1d,
    Tex2d,
    Tex3d,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The description makes no texture (zero size, bad element size, a
    /// mode this dimension cannot use, too many mips).
    Invalid,
    /// A valid layout whose addressing is not implemented here.
    Unsupported,
    /// A buffer is smaller than the layout or the rows need.
    TooSmall,
}

/// One plane of a texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Desc {
    pub dimension: Dimension,
    /// In texels.
    pub width: u32,
    pub height: u32,
    /// Depth of a 3D texture, else the array size.
    pub depth: u32,
    pub mips: u32,
    /// 1, 2, 4, 8 or 16.
    pub element_bytes: u32,
    /// Texels per element side: 1, or 4 for block compression.
    pub block: u32,
    pub samples: u32,
    pub swizzle: Swizzle,
}

/// Elements along one side of mip `mip`, as data and copies see it: texels
/// halve rounding down (to at least 1), then round up to whole elements.
fn dim(texels: u32, mip: u32, block: u32) -> u32 {
    (texels >> mip).max(1).div_ceil(block)
}

/// Elements along one side of mip `mip` for placement (padding, tail,
/// offsets): addrlib halves mip 0's elements rounding up, which can be one
/// more than [`dim`] for odd sizes.
fn padded_dim(texels: u32, mip: u32, block: u32) -> u32 {
    texels.max(1).div_ceil(block).div_ceil(1 << mip)
}

/// Where one mip lives inside a slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mip {
    /// Size in elements (depth 1 unless the texture is 3D).
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    /// Padded size in elements: whole blocks, or the tail's share of one.
    pub pitch: u32,
    pub rows: u32,
    pub depth_pitch: u32,
    /// Byte offset of its first block in the slice (0 in the tail).
    pub offset: u64,
    /// In the mip tail: byte offset inside the tail block and the element
    /// position the mip starts at.
    pub tail: Option<Tail>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tail {
    pub offset: u32,
    pub x: u32,
    pub y: u32,
    pub z: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub desc: Desc,
    /// Block dimensions in elements (linear: the pitch alignment, 1, 1).
    pub block: [u32; 3],
    /// `log2(block[i])` cached for shift/mask coordinate math.
    block_log2: [u8; 3],
    /// 3D blocks span `block[2]` depth slices (GFX10 3D `S` and `D` modes).
    pub thick: bool,
    /// Array slices, depth slabs of `block[2]` slices (thick), or depth
    /// slices (thin and linear 3D).
    pub slices: u32,
    /// Bytes of one slice: its whole mip chain.
    pub slice_size: u64,
    pub size: u64,
    pub alignment: u64,
    /// The first mip in the tail; `mips.len()` without one.
    pub first_tail_mip: u32,
    pub mips: Vec<Mip>,
    /// Byte offsets inside a block of each element coordinate bit, per
    /// axis; empty for linear and unsupported modes.
    pattern: [Vec<u32>; 3],
}

/// Micro tile (256 bytes) patterns by log2 of the element size: for each
/// address bit, the element coordinate bit it takes (`x0`, `y1`, `z0`...),
/// `--` for the bits inside an element. Thin `S`, thin `D`, thick `S`
/// (also the `D` 3D modes). From addrlib's `GFX10_SW_256_S_RBPLUS`,
/// `GFX10_SW_256_D_RBPLUS` and `GFX10_SW_4K_S3_RBPLUS` patterns; the larger
/// blocks add bits Y, X (thin) or Y, X, Z (thick) in turn.
const MICRO: [[&[u8; 16]; 5]; 3] = [
    [
        b"x0x1x2x3y0y1y2y3",
        b"--x0x1x2y0y1y2x3",
        b"----x0x1y0y1y2x2",
        b"------x0y0y1x1x2",
        b"--------y0y1x0x1",
    ],
    [
        b"x0x1x2y1y0y2x3y3",
        b"--x0x1x2y0y1y2x3",
        b"----x0x1y0y1x2y2",
        b"------x0y0x1x2y1",
        b"--------x0y0x1y1",
    ],
    [
        b"x0x1z0y0z1y1x2z2",
        b"--x0z0y0z1y1x1z2",
        b"----x0y0z0y1x1z1",
        b"------x0z0y0x1z1",
        b"--------z0y0x0z1",
    ],
];

/// For each axis, the address bit each coordinate bit lands on.
fn pattern(kind: usize, element_log2: u32, block_log2: u32) -> [Vec<u32>; 3] {
    let mut axes: [Vec<u32>; 3] = Default::default();
    let micro = MICRO[kind][element_log2 as usize];
    for bit in 0..8u32 {
        let (axis, index) = (micro[2 * bit as usize], micro[2 * bit as usize + 1]);
        let axis = match axis {
            b'x' => 0,
            b'y' => 1,
            b'z' => 2,
            _ => continue,
        };
        let index = usize::from(index - b'0');
        let to = &mut axes[axis];
        if to.len() <= index {
            to.resize(index + 1, 0);
        }
        to[index] = bit;
    }
    let order: &[usize] = if kind == 2 { &[1, 0, 2] } else { &[1, 0] };
    for (bit, axis) in (8..block_log2).zip(order.iter().cycle()) {
        axes[*axis].push(bit);
    }
    axes
}

/// Byte offsets inside a block for coordinates 0..2^bits of one axis.
fn spread(bits: &[u32]) -> Vec<u32> {
    (0..1u32 << bits.len())
        .map(|c| {
            bits.iter()
                .enumerate()
                .map(|(i, &to)| ((c >> i) & 1) << to)
                .sum()
        })
        .collect()
}

const MAX_MIPS: u32 = 16;

/// The largest width, height and depth (or array size) accepted, in texels.
/// GFX10's image descriptors hold at most 16384 texels per side, so no
/// texture the GPU can use is refused. The bound also keeps every size
/// computed below within `u64` (and its `u32` steps), which unchecked
/// values from a title would otherwise overflow.
const MAX_EXTENT: u32 = 1 << 14;

/// 256-byte micro tile dimensions by log2 element size, 2D and 3D.
const BLOCK_256_2D: [[u32; 2]; 5] = [[16, 16], [16, 8], [8, 8], [8, 4], [4, 4]];
const BLOCK_256_3D: [[u32; 3]; 5] = [[8, 4, 8], [4, 4, 8], [4, 4, 4], [4, 2, 4], [2, 2, 4]];
const BLOCK_1K_3D: [[u32; 3]; 5] = [[16, 8, 8], [8, 8, 8], [8, 8, 4], [8, 4, 4], [4, 4, 4]];

impl Layout {
    pub fn new(desc: &Desc) -> Result<Layout, Error> {
        let d = *desc;
        let block_log2 = d.swizzle.block_log2().ok_or(Error::Invalid)?;
        let valid = (1..=MAX_EXTENT).contains(&d.width)
            && (1..=MAX_EXTENT).contains(&d.height)
            && (1..=MAX_EXTENT).contains(&d.depth)
            && (1..=MAX_MIPS).contains(&d.mips)
            && d.element_bytes.is_power_of_two()
            && d.element_bytes <= 16
            && matches!(d.block, 1 | 4)
            && d.samples.is_power_of_two()
            && d.samples <= 8
            && (d.samples == 1 || (d.dimension == Dimension::Tex2d && d.mips == 1))
            && (d.dimension != Dimension::Tex1d || d.height == 1)
            && (d.dimension != Dimension::Tex3d
                || matches!(d.swizzle.0, 0 | 5 | 9 | 17 | 21 | 24..=27));
        if !valid {
            return Err(Error::Invalid);
        }
        if block_log2 == 0 {
            Ok(Layout::linear(d))
        } else {
            Ok(Layout::tiled(d, block_log2))
        }
    }

    /// `HwlComputeSurfaceInfoLinear`: rows aligned to 256 bytes, mips packed
    /// smallest first, a 3D texture's depth slices each hold the chain.
    fn linear(d: Desc) -> Layout {
        let bpe = u64::from(d.element_bytes);
        let align = 256 / d.element_bytes;
        let three_d = d.dimension == Dimension::Tex3d;
        let mut mips = vec![];
        let mut offset = 0;
        for i in (0..d.mips).rev() {
            let h = padded_dim(d.height, i, d.block);
            let pitch = padded_dim(d.width, i, d.block).next_multiple_of(align);
            mips.push(Mip {
                width: dim(d.width, i, d.block),
                height: dim(d.height, i, d.block),
                depth: if three_d { dim(d.depth, i, 1) } else { 1 },
                pitch,
                rows: h,
                depth_pitch: if three_d { d.depth } else { 1 },
                offset,
                tail: None,
            });
            offset += u64::from(pitch) * u64::from(h) * bpe;
        }
        mips.reverse();
        Layout {
            desc: d,
            block: [align, 1, 1],
            block_log2: [align.trailing_zeros() as u8, 0, 0],
            thick: false,
            slices: d.depth,
            slice_size: offset,
            size: offset * u64::from(d.depth),
            alignment: 256,
            first_tail_mip: d.mips,
            mips,
            pattern: Default::default(),
        }
    }

    fn tiled(d: Desc, block_log2: u32) -> Layout {
        let element_log2 = d.element_bytes.trailing_zeros();
        let bpe = u64::from(d.element_bytes);
        let block_bytes = 1u64 << block_log2;
        let thick =
            d.dimension == Dimension::Tex3d && (d.swizzle.standard() || d.swizzle.display());
        let block = if thick {
            // ComputeThickBlockDimension
            let amp = (block_log2 - 10) / 3;
            let rest = (block_log2 - 10) % 3;
            let b = BLOCK_1K_3D[element_log2 as usize];
            [
                b[0] << amp,
                b[1] << (amp + rest / 2),
                b[2] << (amp + u32::from(rest != 0)),
            ]
        } else {
            // ComputeThinBlockDimension
            let samples_log2 = d.samples.trailing_zeros();
            let elements_log2 = block_log2 - element_log2 - samples_log2;
            let wide = samples_log2 & 1 == 0 || block_log2 & 1 != 0;
            let w = (elements_log2 + u32::from(wide)) / 2;
            [1 << w, 1 << (elements_log2 - w), 1]
        };
        let slices = d.depth.next_multiple_of(block[2]);
        let three_d = d.dimension == Dimension::Tex3d;
        // Mip depths placed by a thick layout (thin ones store depth as
        // slices).
        let mip_depth = |i: u32| if thick { padded_dim(d.depth, i, 1) } else { 1 };
        let depth_of = |i: u32| if three_d { dim(d.depth, i, 1) } else { 1 };
        let (width, height) = (|i| dim(d.width, i, d.block), |i| dim(d.height, i, d.block));
        let padded = |i| {
            (
                padded_dim(d.width, i, d.block),
                padded_dim(d.height, i, d.block),
            )
        };
        let addressable = !d.swizzle.xor() && d.samples == 1;
        let pattern = if addressable {
            let kind = if thick {
                2
            } else {
                usize::from(d.swizzle.display())
            };
            pattern(kind, element_log2, block_log2).map(|bits| spread(&bits))
        } else {
            Default::default()
        };
        let mut mips = Vec::with_capacity(d.mips as usize);
        let mut first_tail_mip = d.mips;
        // GFX10 places the entire mip chain in each depth slab (larpcity/larp#4123,
        // ported by oVolkra in skuza-oss/vodka#991, GPL-3.0-or-later). For thin
        // textures block[2] is one, so a slab is just an array or depth slice.
        let slab_bytes =
            |pitch: u32, rows: u32| u64::from(pitch) * u64::from(rows) * bpe * u64::from(block[2]);
        let slice_size;
        if d.mips == 1 {
            let pitch = width(0).next_multiple_of(block[0]);
            let rows = height(0).next_multiple_of(block[1]);
            mips.push(Mip {
                width: width(0),
                height: height(0),
                depth: depth_of(0),
                pitch,
                rows,
                depth_pitch: if three_d { slices } else { 1 },
                offset: 0,
                tail: None,
            });
            slice_size = slab_bytes(pitch, rows) * u64::from(d.samples);
        } else {
            // GetMipTailDim: the largest mip the tail takes.
            let mut tail_max = block;
            if thick {
                match block_log2 % 3 {
                    0 => tail_max[1] >>= 1,
                    1 => tail_max[0] >>= 1,
                    _ => tail_max[2] >>= 1,
                }
            } else {
                tail_max[0] >>= 1;
            }
            // GetMaxNumMipsInTail; 256-byte blocks have no tail
            // (`ComputeSurfaceInfoMicroTiled`).
            let effective = if thick {
                block_log2 - (block_log2 - 8) / 3
            } else {
                block_log2
            };
            let max_in_tail = match effective {
                8 => 0,
                9..=11 => 1 + (1 << (effective - 9)),
                _ => effective - 4,
            };
            // dsMipmapHtileFix: 8- and 16-bit depth enter the tail as 32-bit.
            let mut fixed = tail_max;
            if d.swizzle.z_order() && element_log2 <= 1 {
                let b = BLOCK_256_2D[element_log2 as usize];
                fixed[0] /= b[0] / BLOCK_256_2D[2][0];
                fixed[1] /= b[1] / BLOCK_256_2D[2][1];
            }
            for i in 0..d.mips {
                let (w, h) = padded(i);
                // IsInMipTail tests width, height and mip count. A deep mip
                // can occupy the tail block of several slabs.
                if w <= fixed[0] && h <= fixed[1] && d.mips - i <= max_in_tail {
                    first_tail_mip = i;
                    break;
                }
                let pitch = w.next_multiple_of(block[0]);
                let rows = h.next_multiple_of(block[1]);
                let depth = mip_depth(i).next_multiple_of(block[2]);
                mips.push(Mip {
                    width: width(i),
                    height: height(i),
                    depth: depth_of(i),
                    pitch,
                    rows,
                    depth_pitch: if three_d { depth } else { 1 },
                    offset: 0,
                    tail: None,
                });
            }
            // Standard mips from the smallest up, after the tail block.
            let mut offset = if first_tail_mip < d.mips {
                block_bytes
            } else {
                0
            };
            for m in mips.iter_mut().rev() {
                m.offset = offset;
                offset += slab_bytes(m.pitch, m.rows);
            }
            slice_size = offset;
            let micro = if thick {
                let b = BLOCK_256_3D[element_log2 as usize];
                [b[0], b[1]]
            } else {
                BLOCK_256_2D[element_log2 as usize]
            };
            let (mut pitch, mut rows) = (tail_max[0], tail_max[1]);
            for i in first_tail_mip..d.mips {
                let m = max_in_tail - 1 - (i - first_tail_mip);
                let offset = if m > 6 { 16 << m } else { m << 8 };
                // Address bits 8.. of the offset, odd ones x, even ones y.
                let bits = |from: u32| (0..6).map(|b| ((offset >> (from + 2 * b)) & 1) << b).sum();
                let (mut x, mut y): (u32, u32) = (bits(9), bits(8));
                if block_log2 & 1 != 0 {
                    std::mem::swap(&mut x, &mut y);
                    if element_log2 & 1 != 0 {
                        y = (y << 1) | (x & 1);
                        x >>= 1;
                    }
                }
                let tx = x * micro[0];
                let ty = y * micro[1];
                let tz = 0;
                let tail_offset = if thick {
                    if !pattern[0].is_empty() {
                        pattern[0][tx as usize] | pattern[1][ty as usize] | pattern[2][tz as usize]
                    } else {
                        (0..6)
                            .map(|b| {
                                (((y >> b) & 1) << (8 + 3 * b)) | (((x >> b) & 1) << (9 + 3 * b))
                            })
                            .sum()
                    }
                } else {
                    offset
                };
                mips.push(Mip {
                    width: width(i),
                    height: height(i),
                    depth: depth_of(i),
                    pitch,
                    rows,
                    depth_pitch: if thick {
                        mip_depth(i).next_multiple_of(BLOCK_256_3D[element_log2 as usize][2])
                    } else {
                        1
                    },
                    offset: 0,
                    tail: Some(Tail {
                        offset: tail_offset,
                        x: tx,
                        y: ty,
                        z: tz,
                    }),
                });
                pitch = (pitch >> 1).max(micro[0]);
                rows = (rows >> 1).max(micro[1]);
            }
        }
        let slices = slices / block[2];
        Layout {
            desc: d,
            block,
            block_log2: [
                block[0].trailing_zeros() as u8,
                block[1].trailing_zeros() as u8,
                block[2].trailing_zeros() as u8,
            ],
            thick,
            slices,
            slice_size,
            size: slice_size * u64::from(slices),
            alignment: block_bytes,
            first_tail_mip,
            mips,
            pattern,
        }
    }

    /// Whether [`Layout::offset`] and the copies work for this layout:
    /// linear and the modes without pipe or bank XOR, single-sampled.
    ///
    /// shortcut: no addressing for the XOR modes (`_X`, `_T`) and MSAA;
    /// they need the GPU's pipe and bank configuration (Series X and S
    /// differ). Titles use them for render targets and depth, which the
    /// host renders; add them when a title copies into or out of one.
    pub fn addressable(&self) -> bool {
        self.desc.swizzle == Swizzle::LINEAR || !self.pattern[0].is_empty()
    }

    /// The slice and the depth inside it for `z` (an array slice or a 3D
    /// depth slice).
    fn split(&self, z: u32) -> (u32, u32) {
        if self.thick {
            let bz = self.block_log2[2];
            (z >> bz, z & ((1 << bz) - 1))
        } else {
            (z, 0)
        }
    }

    /// Byte offset of element (`x`, `y`) of mip `mip` in array slice or
    /// depth slice `z`. Coordinates must lie inside the mip.
    pub fn offset(&self, mip: u32, x: u32, y: u32, z: u32) -> Result<u64, Error> {
        let m = self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        let depth = if self.desc.dimension == Dimension::Tex3d {
            m.depth
        } else {
            self.slices
        };
        let inside = x < m.width && y < m.height && z < depth;
        if !inside || !self.addressable() {
            return Err(if inside {
                Error::Unsupported
            } else {
                Error::Invalid
            });
        }
        let (slice, z) = self.split(z);
        let base = u64::from(slice) * self.slice_size + m.offset;
        if self.desc.swizzle == Swizzle::LINEAR {
            let row = u64::from(y) * u64::from(m.pitch) + u64::from(x);
            return Ok(base + row * u64::from(self.desc.element_bytes));
        }
        Ok(base + self.row(m, y, z) + self.column(m, x))
    }

    /// The part of an address that depends on the row (and depth in a
    /// thick block).
    fn row(&self, m: &Mip, y: u32, z: u32) -> u64 {
        let [bw_l2, bh_l2, _] = self.block_log2;
        let log2 = self.alignment.trailing_zeros();
        // In the tail the pattern of the shifted position gives the mip's
        // offset inside the tail block.
        let y = y + m.tail.map_or(0, |t| t.y);
        let z = z + m.tail.map_or(0, |t| t.z);
        let blocks = u64::from(y >> bh_l2) * u64::from(m.pitch >> bw_l2);
        (blocks << log2)
            + u64::from(
                self.pattern[1][(y & ((1 << bh_l2) - 1)) as usize] | self.pattern[2][z as usize],
            )
    }

    /// The part of an address that depends on the column.
    fn column(&self, m: &Mip, x: u32) -> u64 {
        let bw_l2 = self.block_log2[0];
        let x = x + m.tail.map_or(0, |t| t.x);
        (u64::from(x >> bw_l2) << self.alignment.trailing_zeros())
            + u64::from(self.pattern[0][(x & ((1 << bw_l2) - 1)) as usize])
    }

    /// Depth slices a subresource of mip `mip` covers: the mip's depth for
    /// 3D textures, else 1 (one array slice).
    pub fn subresource_depth(&self, mip: u32) -> u32 {
        self.mips.get(mip as usize).map_or(0, |m| m.depth)
    }

    /// The bytes from the texture's start that mip `first` and the smaller
    /// ones take: the smaller a mip, the nearer the start it lies, so a
    /// title that streams textures has memory for the smaller mips only and
    /// another texture right behind them. All of the layout where slices
    /// follow each other (each holds its whole chain).
    pub fn bytes_from(&self, first: u32) -> u64 {
        let whole = first == 0
            || self.slices != 1
            || self.thick
            || self.desc.dimension == Dimension::Tex3d
            || self.desc.samples != 1
            || first >= self.desc.mips;
        if whole {
            return self.size;
        }
        self.mips[first as usize..]
            .iter()
            .map(|m| match m.tail {
                Some(_) => self.alignment,
                None => {
                    m.offset
                        + u64::from(m.pitch)
                            * u64::from(m.rows)
                            * u64::from(self.desc.element_bytes)
                }
            })
            .max()
            .unwrap_or(self.size)
            .min(self.size)
    }

    /// Copies one subresource out of tiled memory (the whole texture,
    /// [`Layout::size`] bytes, or the [`Layout::bytes_from`] of the mip)
    /// into linear rows: mip `mip` of array slice
    /// `slice` (3D: every depth slice of the mip, `slice` 0). Rows are
    /// `row_pitch` bytes apart, depth slices `depth_pitch`.
    pub fn detile(
        &self,
        tiled: &[u8],
        mip: u32,
        slice: u32,
        linear: &mut [u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        let region = self.validate_region(
            tiled.len(),
            linear.len(),
            self.bytes_from(mip),
            mip,
            slice,
            row_pitch,
            depth_pitch,
        )?;
        if self.desc.swizzle == Swizzle::LINEAR {
            self.walk_linear::<true>(&region, tiled, linear, row_pitch, depth_pitch);
            return Ok(());
        }
        #[cfg(target_arch = "x86_64")]
        if !self.thick
            && self.desc.swizzle.0 < 16
            && fast_detile_enabled()
            && self.try_detile_avx2_validated(&region, tiled, linear, row_pitch, depth_pitch)
        {
            return Ok(());
        }
        self.walk_validated::<true>(&region, tiled, linear, row_pitch, depth_pitch);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn validate_region(
        &self,
        tiled_len: usize,
        linear_len: usize,
        tiled_need: u64,
        mip: u32,
        slice: u32,
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<ValidatedRegion<'_>, Error> {
        let m = self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        let depth = m.depth;
        let first = if self.desc.dimension == Dimension::Tex3d {
            if slice != 0 {
                return Err(Error::Invalid);
            }
            0
        } else {
            slice
        };
        if first >= self.slices {
            return Err(Error::Invalid);
        }
        if !self.addressable() {
            return Err(Error::Unsupported);
        }
        let n = self.desc.element_bytes as usize;
        let bytes = m.width as usize * n;
        let slice_len = (m.height as usize - 1)
            .checked_mul(row_pitch)
            .and_then(|offset| offset.checked_add(bytes))
            .ok_or(Error::TooSmall)?;
        if row_pitch < bytes || (depth > 1 && depth_pitch < slice_len) {
            return Err(Error::TooSmall);
        }
        let need = (depth as usize - 1)
            .checked_mul(depth_pitch)
            .and_then(|offset| offset.checked_add(slice_len))
            .ok_or(Error::TooSmall)?;
        if tiled_len < tiled_need as usize || linear_len < need {
            return Err(Error::TooSmall);
        }
        Ok(ValidatedRegion { m, first, depth, n })
    }

    /// Attempts tile-major AVX2 256-byte micro-tile detiling. Returns `Ok(true)`
    /// when handled, `Ok(false)` to fall back to the scalar walk, or `Err` on
    /// invalid arguments / undersized buffers.
    #[cfg(all(target_arch = "x86_64", test))]
    fn try_detile_avx2(
        &self,
        src: &[u8],
        mip: u32,
        slice: u32,
        dst: &mut [u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<bool, Error> {
        let region = self.validate_region(
            src.len(),
            dst.len(),
            self.bytes_from(mip),
            mip,
            slice,
            row_pitch,
            depth_pitch,
        )?;
        Ok(self.try_detile_avx2_validated(&region, src, dst, row_pitch, depth_pitch))
    }

    #[cfg(target_arch = "x86_64")]
    fn try_detile_avx2_validated(
        &self,
        region: &ValidatedRegion<'_>,
        src: &[u8],
        dst: &mut [u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> bool {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return false;
        }
        let ValidatedRegion { m, first, depth, n } = *region;
        if self.thick || self.desc.swizzle == Swizzle::LINEAR || self.desc.swizzle.0 >= 16 {
            return false;
        }
        let kind = usize::from(self.desc.swizzle.display());
        let Some((kernel, mw, mh)) = MicroTileKernel::pick(kind, self.desc.element_bytes) else {
            return false;
        };
        if m.tail
            .is_some_and(|t| !t.x.is_multiple_of(mw) || !t.y.is_multiple_of(mh))
        {
            return false;
        }
        let full_w = (m.width / mw) as usize;
        let full_h = (m.height / mh) as usize;
        if full_w == 0 || full_h == 0 {
            return false;
        }
        let covered_w = full_w * mw as usize;
        let covered_h = full_h * mh as usize;
        let rem_w = m.width as usize - covered_w;
        let rem_h = m.height as usize - covered_h;
        let has_right = rem_w > 0;
        let has_bottom = rem_h > 0;
        let right_col = if has_right {
            let off = self.column(m, covered_w as u32) as usize;
            if !off.is_multiple_of(256) {
                return false;
            }
            Some((off, rem_w * n))
        } else {
            None
        };
        thread_local! {
            static COL_OFFS: std::cell::RefCell<Vec<usize>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        COL_OFFS.with(|cell| {
            let mut tls = cell.try_borrow_mut();
            let mut fallback = Vec::new();
            let col_offs: &mut Vec<usize> = match &mut tls {
                Ok(v) => v,
                Err(_) => &mut fallback,
            };
            col_offs.clear();
            let mut max_col = right_col.map_or(0, |(off, _)| off);
            for tx_idx in 0..full_w {
                let off = self.column(m, tx_idx as u32 * mw) as usize;
                if !off.is_multiple_of(256) {
                    return false;
                }
                max_col = max_col.max(off);
                col_offs.push(off);
            }
            let total_strips = full_h + usize::from(has_bottom);
            // Validate every strip (including optional right/bottom edge tiles)
            // upfront before entering AVX2 stores so we never partially populate
            // `dst` and fall back to scalar.
            for z in 0..depth {
                let (s, inner) = self.split(first + z);
                let base = u64::from(s) * self.slice_size + m.offset;
                for ty_idx in 0..total_strips {
                    let row_base = (base + self.row(m, ty_idx as u32 * mh, inner)) as usize;
                    if !row_base.is_multiple_of(256)
                        || row_base
                            .checked_add(max_col)
                            .and_then(|o| o.checked_add(256))
                            .is_none_or(|end| end > src.len())
                    {
                        return false;
                    }
                }
            }
            for z in 0..depth {
                let (s, inner) = self.split(first + z);
                let base = u64::from(s) * self.slice_size + m.offset;
                let slice_dst = z as usize * depth_pitch;
                for ty_idx in 0..full_h {
                    let ty = ty_idx as u32 * mh;
                    let row_base = (base + self.row(m, ty, inner)) as usize;
                    let strip_dst = slice_dst + ty as usize * row_pitch;
                    // SAFETY: `is_x86_feature_detected!("avx2")` was verified above;
                    // upfront validation proved every `row_base + col + 256 <= src.len()`
                    // (including `right_col`), and `validate_region` proved every strip
                    // and partial right edge fits in `dst`.
                    unsafe {
                        let dst_ptr = dst.as_mut_ptr().add(strip_dst);
                        if let Some((rcol, rem_w_bytes)) = right_col {
                            match kernel {
                                MicroTileKernel::S4x4_16B => avx2::detile_strip_with_right_4x4_16b_s(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, rcol, rem_w_bytes, row_pitch,
                                ),
                                MicroTileKernel::D4x4_16B => avx2::detile_strip_with_right_4x4_16b_d(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, rcol, rem_w_bytes, row_pitch,
                                ),
                                MicroTileKernel::D8x4_8B => avx2::detile_strip_with_right_8x4_8b_d(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, rcol, rem_w_bytes, row_pitch,
                                ),
                                MicroTileKernel::S8x8_4B => avx2::detile_strip_with_right_8x8_4b_s(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, rcol, rem_w_bytes, row_pitch,
                                ),
                                MicroTileKernel::D8x8_4B => avx2::detile_strip_with_right_8x8_4b_d(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, rcol, rem_w_bytes, row_pitch,
                                ),
                                MicroTileKernel::S16x16_1B => avx2::detile_strip_with_right_16x16_1b_s(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, rcol, rem_w_bytes, row_pitch,
                                ),
                            }
                        } else {
                            match kernel {
                                MicroTileKernel::S4x4_16B => avx2::detile_strip_4x4_16b_s(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, row_pitch,
                                ),
                                MicroTileKernel::D4x4_16B => avx2::detile_strip_4x4_16b_d(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, row_pitch,
                                ),
                                MicroTileKernel::D8x4_8B => avx2::detile_strip_8x4_8b_d(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, row_pitch,
                                ),
                                MicroTileKernel::S8x8_4B => avx2::detile_strip_8x8_4b_s(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, row_pitch,
                                ),
                                MicroTileKernel::D8x8_4B => avx2::detile_strip_8x8_4b_d(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, row_pitch,
                                ),
                                MicroTileKernel::S16x16_1B => avx2::detile_strip_16x16_1b_s(
                                    src.as_ptr(), dst_ptr, row_base, col_offs, row_pitch,
                                ),
                            }
                        }
                    }
                }
                if has_bottom {
                    let ty = covered_h as u32;
                    let row_base = (base + self.row(m, ty, inner)) as usize;
                    let strip_dst = slice_dst + covered_h * row_pitch;
                    // SAFETY: upfront validation proved `row_base + col + 256 <= src.len()`
                    // for all `col_offs` and optional `right_col`, and `validate_region`
                    // proved `rem_h` rows fit in `dst` without touching padding.
                    unsafe {
                        let dst_ptr = dst.as_mut_ptr().add(strip_dst);
                        match kernel {
                            MicroTileKernel::S4x4_16B => avx2::detile_bottom_strip_4x4_16b_s(
                                src.as_ptr(), dst_ptr, row_base, col_offs, right_col, row_pitch, rem_h,
                            ),
                            MicroTileKernel::D4x4_16B => avx2::detile_bottom_strip_4x4_16b_d(
                                src.as_ptr(), dst_ptr, row_base, col_offs, right_col, row_pitch, rem_h,
                            ),
                            MicroTileKernel::D8x4_8B => avx2::detile_bottom_strip_8x4_8b_d(
                                src.as_ptr(), dst_ptr, row_base, col_offs, right_col, row_pitch, rem_h,
                            ),
                            MicroTileKernel::S8x8_4B => avx2::detile_bottom_strip_8x8_4b_s(
                                src.as_ptr(), dst_ptr, row_base, col_offs, right_col, row_pitch, rem_h,
                            ),
                            MicroTileKernel::D8x8_4B => avx2::detile_bottom_strip_8x8_4b_d(
                                src.as_ptr(), dst_ptr, row_base, col_offs, right_col, row_pitch, rem_h,
                            ),
                            MicroTileKernel::S16x16_1B => avx2::detile_bottom_strip_16x16_1b_s(
                                src.as_ptr(), dst_ptr, row_base, col_offs, right_col, row_pitch, rem_h,
                            ),
                        }
                    }
                }
            }
            let batched = (depth as u64) * (m.width as u64) * (m.height as u64) * (n as u64);
            if batched != 0 {
                STRIP_BYTES.fetch_add(batched, std::sync::atomic::Ordering::Relaxed);
            }
            if col_offs.capacity() > 4096 {
                col_offs.clear();
                col_offs.shrink_to(4096);
            }
            true
        })
    }

    /// The reverse of [`Layout::detile`]: linear rows into tiled memory.
    pub fn tile(
        &self,
        tiled: &mut [u8],
        mip: u32,
        slice: u32,
        linear: &[u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        self.walk::<false>(linear, tiled, mip, slice, row_pitch, depth_pitch)
    }

    /// Copies contiguous runs in one direction between the two layouts.
    #[allow(clippy::too_many_arguments)]
    fn walk<const DETILE: bool>(
        &self,
        src: &[u8],
        dst: &mut [u8],
        mip: u32,
        slice: u32,
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        let (tiled_len, linear_len) = if DETILE {
            (src.len(), dst.len())
        } else {
            (dst.len(), src.len())
        };
        let region = self.validate_region(
            tiled_len,
            linear_len,
            self.bytes_from(mip),
            mip,
            slice,
            row_pitch,
            depth_pitch,
        )?;
        self.walk_validated::<DETILE>(&region, src, dst, row_pitch, depth_pitch);
        Ok(())
    }

    #[inline]
    fn walk_linear<const DETILE: bool>(
        &self,
        region: &ValidatedRegion<'_>,
        src: &[u8],
        dst: &mut [u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) {
        let ValidatedRegion { m, first, depth, n } = *region;
        let bytes = m.width as usize * n;
        for z in 0..depth {
            let (s, _) = self.split(first + z);
            let base = u64::from(s) * self.slice_size + m.offset;
            for y in 0..m.height {
                let linear_row = z as usize * depth_pitch + y as usize * row_pitch;
                let tiled_row = base + u64::from(y) * u64::from(m.pitch) * n as u64;
                copy_run::<DETILE>(src, dst, tiled_row as usize, linear_row, bytes);
            }
        }
    }

    fn walk_validated<const DETILE: bool>(
        &self,
        region: &ValidatedRegion<'_>,
        src: &[u8],
        dst: &mut [u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) {
        if self.desc.swizzle == Swizzle::LINEAR {
            self.walk_linear::<DETILE>(region, src, dst, row_pitch, depth_pitch);
            return;
        }
        let ValidatedRegion { m, first, depth, n } = *region;
        let bytes = m.width as usize * n;
        // The row and depth contribute one common base to every column, so
        // the same contiguous runs repeat on every row, including mip tails.
        thread_local! {
            static RUNS: std::cell::RefCell<Vec<(usize, usize, usize)>> =
                const { std::cell::RefCell::new(Vec::new()) };
        }
        RUNS.with(|runs| {
            let mut tls = runs.try_borrow_mut();
            let mut fallback = Vec::new();
            let runs: &mut Vec<(usize, usize, usize)> = match &mut tls {
                Ok(v) => v,
                Err(_) => &mut fallback,
            };
            runs.clear();
            let mut first_linear = 0;
            let mut first_tiled = self.column(m, 0) as usize;
            for x in 1..m.width {
                let offset = self.column(m, x) as usize;
                let at = x as usize * n;
                if offset != first_tiled + (at - first_linear) {
                    runs.push((first_tiled, first_linear, at - first_linear));
                    first_tiled = offset;
                    first_linear = at;
                }
            }
            runs.push((first_tiled, first_linear, bytes - first_linear));
            // A mip can end partway through the last run. Check the other runs
            // once so each row can copy them as fixed-size chunks.
            let (body, last) = runs.split_at(runs.len().saturating_sub(1));
            let chunk_size = body.first().map(|run| run.2).filter(|&size| {
                body.iter()
                    .all(|&(offset, _, len)| len == size && offset.is_multiple_of(size))
            });
            let mut batched = 0;
            for z in 0..depth {
                let (s, inner) = self.split(first + z);
                let base = u64::from(s) * self.slice_size + m.offset;
                let mut y = 0;
                // Traverse the column table once for adjacent rows. Never infer
                // a row stride in tiled space, even for small mip tails.
                if DETILE && body.len() >= 2 && matches!(chunk_size, Some(8 | 16 | 32 | 64 | 128)) {
                    while y + 1 < m.height {
                        let linear = z as usize * depth_pitch + y as usize * row_pitch;
                        let count = if m.height - y >= 4 { 4 } else { 2 };
                        let mut bases = [0; 4];
                        for i in 0..count {
                            bases[i] = (base + self.row(m, y + i as u32, inner)) as usize;
                        }
                        macro_rules! strip {
                            ($size:literal) => {
                                if count == 4 {
                                    copy_strip::<$size, 4>(src, dst, body, bases, linear, row_pitch)
                                } else {
                                    copy_strip::<$size, 2>(src, dst, body, bases, linear, row_pitch)
                                }
                            };
                        }
                        match chunk_size {
                            Some(8) => strip!(8),
                            Some(16) => strip!(16),
                            Some(32) => strip!(32),
                            Some(64) => strip!(64),
                            Some(128) => strip!(128),
                            _ => unreachable!(),
                        }
                        for (i, &at) in bases[..count].iter().enumerate() {
                            copy_runs::<0, true>(src, dst, last, at, linear + i * row_pitch);
                        }
                        batched += (count * bytes) as u64;
                        y += count as u32;
                    }
                }
                for y in y..m.height {
                    let linear_row = z as usize * depth_pitch + y as usize * row_pitch;
                    let tiled_row = (base + self.row(m, y, inner)) as usize;
                    match chunk_size {
                        Some(8) if tiled_row.is_multiple_of(8) => {
                            copy_runs::<8, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        Some(16) if tiled_row.is_multiple_of(16) => {
                            copy_runs::<16, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        Some(32) if tiled_row.is_multiple_of(32) => {
                            copy_runs::<32, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        Some(64) if tiled_row.is_multiple_of(64) => {
                            copy_runs::<64, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        Some(128) if tiled_row.is_multiple_of(128) => {
                            copy_runs::<128, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        _ => copy_runs::<0, DETILE>(src, dst, body, tiled_row, linear_row),
                    }
                    copy_runs::<0, DETILE>(src, dst, last, tiled_row, linear_row);
                }
            }
            if batched != 0 {
                STRIP_BYTES.fetch_add(batched, std::sync::atomic::Ordering::Relaxed);
            }
            if runs.capacity() > 16_384 {
                runs.clear();
                runs.shrink_to(16_384);
            }
        });
    }
}

static STRIP_BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Bytes detiled using the multi-row path since process start.
///
/// The AVX2 micro-tile path counts all active bytes of a handled subresource
/// (`width * height * element_bytes * depth`) because full, right-edge, and
/// bottom-edge 256-byte micro-tiles all execute through the multi-row AVX2
/// kernels. The scalar walk counts only paired 2- or 4-row strips
/// (`(height & !1) * width * element_bytes * depth`), omitting the final row
/// on odd heights.
pub fn strip_bytes() -> u64 {
    STRIP_BYTES.load(std::sync::atomic::Ordering::Relaxed)
}

fn copy_strip<const N: usize, const ROWS: usize>(
    src: &[u8],
    dst: &mut [u8],
    runs: &[(usize, usize, usize)],
    bases: [usize; 4],
    linear: usize,
    pitch: usize,
) {
    for &(col, offset, _) in runs {
        for (i, &base) in bases[..ROWS].iter().enumerate() {
            let at = linear + i * pitch + offset;
            dst[at..at + N].copy_from_slice(&src[base + col..base + col + N]);
        }
    }
}

fn copy_run<const DETILE: bool>(
    src: &[u8],
    dst: &mut [u8],
    tiled: usize,
    linear: usize,
    len: usize,
) {
    let (from, to) = if DETILE {
        (tiled, linear)
    } else {
        (linear, tiled)
    };
    dst[to..][..len].copy_from_slice(&src[from..][..len]);
}

/// A row of equal runs is contiguous in linear memory. Treat it as a
/// slice of arrays so only the tiled chunk needs a bounds check per copy.
/// Use the byte ranges for irregular runs and the last run of each row.
fn copy_runs<const N: usize, const DETILE: bool>(
    src: &[u8],
    dst: &mut [u8],
    runs: &[(usize, usize, usize)],
    tiled_row: usize,
    linear_row: usize,
) {
    if N == 0 {
        for &(tiled, linear, len) in runs {
            copy_run::<DETILE>(src, dst, tiled_row + tiled, linear_row + linear, len);
        }
    } else if DETILE {
        let tiled = src.as_chunks::<N>().0;
        let linear = dst[linear_row..][..runs.len() * N].as_chunks_mut::<N>().0;
        for (out, &(offset, ..)) in linear.iter_mut().zip(runs) {
            *out = tiled[(tiled_row + offset) / N];
        }
    } else {
        let tiled = dst.as_chunks_mut::<N>().0;
        let linear = src[linear_row..][..runs.len() * N].as_chunks::<N>().0;
        for (input, &(offset, ..)) in linear.iter().zip(runs) {
            tiled[(tiled_row + offset) / N] = *input;
        }
    }
}

/// What a DXGI format stores per element: bytes, texels per element side
/// (4 for block compression), and whether its stencil is a second plane
/// (the GPU keeps depth and stencil apart).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub bytes: u32,
    pub block: u32,
    pub stencil: bool,
}

/// By DXGI format number. `None` for 96-bit, 1-bit, packed 4:2:2 and video
/// formats.
///
/// shortcut: those formats have no layout here; add them when a title uses
/// one.
pub fn format(dxgi: u32) -> Option<Format> {
    let (bytes, block, stencil) = match dxgi {
        1..=4 => (16, 1, false),
        9..=18 => (8, 1, false),
        19..=22 | 44..=47 => (4, 1, true),
        23..=43 | 67 | 87..=93 | 116 | 117 => (4, 1, false),
        48..=59 | 85 | 86 | 115 => (2, 1, false),
        118..=120 => (2, 1, true),
        60..=65 => (1, 1, false),
        70..=72 | 79..=81 => (8, 4, false),
        73..=78 | 82..=84 | 94..=99 => (16, 4, false),
        _ => return None,
    };
    Some(Format {
        bytes,
        block,
        stencil,
    })
}

/// A texture as the console allocates it: a D3D12-style description with
/// a swizzle mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextureDesc {
    pub dimension: Dimension,
    /// In texels.
    pub width: u32,
    pub height: u32,
    /// Depth of a 3D texture, else the array size.
    pub depth_or_array: u32,
    /// 0: the full chain.
    pub mips: u32,
    /// DXGI format number.
    pub format: u32,
    pub samples: u32,
    pub swizzle: Swizzle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plane {
    /// From the start of the texture.
    pub offset: u64,
    pub stencil: bool,
    pub layout: Layout,
}

/// Every data plane of a texture (depth, then stencil), placed one after
/// the other.
///
/// shortcut: no compression metadata planes (HTILE, CMASK, FMASK, DCC);
/// the console adds them to render targets and depth buffers unless the
/// description denies them, so those are smaller here than on the console.
/// The host GPU renders them, so nothing reads that memory; add the planes
/// if a title sizes a pool from console sizes and runs out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    pub planes: Vec<Plane>,
    pub size: u64,
    pub alignment: u64,
}

impl Texture {
    pub fn new(desc: &TextureDesc) -> Result<Texture, Error> {
        let f = format(desc.format).ok_or(Error::Invalid)?;
        let depth3d = if desc.dimension == Dimension::Tex3d {
            desc.depth_or_array
        } else {
            1
        };
        let mips = match desc.mips {
            0 => {
                32 - desc
                    .width
                    .max(desc.height)
                    .max(depth3d)
                    .max(1)
                    .leading_zeros()
            }
            n => n,
        };
        let plane = |bytes| Desc {
            dimension: desc.dimension,
            width: desc.width,
            height: desc.height,
            depth: desc.depth_or_array,
            mips,
            element_bytes: bytes,
            block: f.block,
            samples: desc.samples.max(1),
            swizzle: desc.swizzle,
        };
        let mut planes = vec![Plane {
            offset: 0,
            stencil: false,
            layout: Layout::new(&plane(f.bytes))?,
        }];
        if f.stencil {
            let layout = Layout::new(&plane(1))?;
            let offset = planes[0].layout.size.next_multiple_of(layout.alignment);
            planes.push(Plane {
                offset,
                stencil: true,
                layout,
            });
        }
        let last = &planes[planes.len() - 1];
        let size = last.offset + last.layout.size;
        let alignment = planes.iter().map(|p| p.layout.alignment).max().unwrap_or(1);
        Ok(Texture {
            planes,
            size,
            alignment,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thick_3d_slabs_keep_all_mips_separate() {
        // 64KB SW_64KB_S (9), RGBA8 (4 BPE), 128x128x64 full mip chain.
        let tex = Texture::new(&TextureDesc {
            dimension: Dimension::Tex3d,
            width: 128,
            height: 128,
            depth_or_array: 64,
            mips: 0,
            format: 28,
            samples: 1,
            swizzle: Swizzle(9),
        })
        .unwrap();
        let l = &tex.planes[0].layout;
        assert!(l.thick);
        assert_eq!(l.block, [32, 32, 16]);
        assert_eq!(l.first_tail_mip, 3);
        // Per 16 planes: 64 KiB of tail, then 64, 256 and 1024 KiB for mips 2, 1 and 0.
        assert_eq!(l.slices, 4);
        assert_eq!(l.mips[2].offset, 64 * 1024);
        assert_eq!(l.mips[1].offset, 128 * 1024);
        assert_eq!(l.mips[0].offset, 384 * 1024);
        assert_eq!(l.slice_size, 1408 * 1024);
        assert_eq!(l.size, 4 * 1408 * 1024);
        assert_eq!(l.offset(1, 0, 0, 16).unwrap(), (1408 + 128) * 1024);

        // Write every level before reading any back, so overlapping levels fail.
        let mut tiled = vec![0u8; l.size as usize];
        let mut levels = Vec::new();
        for (mip, m) in l.mips.iter().enumerate() {
            let mip = mip as u32;
            if let Some(t) = m.tail {
                assert_eq!(u64::from(t.offset), l.offset(mip, 0, 0, 0).unwrap());
            }
            let row_pitch = m.width as usize * 4;
            let depth_pitch = m.height as usize * row_pitch;
            let linear_len = m.depth as usize * depth_pitch;
            let src: Vec<u8> = (0..linear_len)
                .map(|i| (i + i / depth_pitch + mip as usize * 17) as u8)
                .collect();
            l.tile(&mut tiled, mip, 0, &src, row_pitch, depth_pitch)
                .unwrap();
            levels.push((mip, src, row_pitch, depth_pitch));
        }
        for (mip, src, row_pitch, depth_pitch) in levels {
            let mut roundtrip = vec![0u8; src.len()];
            l.detile(&tiled, mip, 0, &mut roundtrip, row_pitch, depth_pitch)
                .unwrap();
            assert!(roundtrip == src, "mip {mip} 3D round-trip mismatch");
        }
    }

    #[test]
    fn thick_3d_deep_mip_tail_repeats_in_each_slab() {
        let tex = Texture::new(&TextureDesc {
            dimension: Dimension::Tex3d,
            width: 16,
            height: 16,
            depth_or_array: 64,
            mips: 0,
            format: 28,
            samples: 1,
            swizzle: Swizzle(9),
        })
        .unwrap();
        let l = &tex.planes[0].layout;
        assert_eq!(l.first_tail_mip, 0);
        assert!(l.mips.iter().all(|m| m.tail.is_some()));
        assert_eq!((l.slices, l.slice_size, l.size), (4, 0x10000, 0x40000));
        // GFX10 places the first tail level at x=16 within each block.
        let mut tiled = vec![0; 0x40000];
        for z in [0, 16, 32, 48] {
            let at = 0x8000 + (z / 16) * 0x10000;
            assert_eq!(l.offset(0, 0, 0, z).unwrap(), u64::from(at));
            tiled[at as usize] = z as u8 + 1;
        }
        let mut rows = vec![0; 64 * 1024];
        l.detile(&tiled, 0, 0, &mut rows, 64, 1024).unwrap();
        for z in [0, 16, 32, 48] {
            assert_eq!(rows[z * 1024], z as u8 + 1);
        }
    }

    #[test]
    fn thick_3d_rgba8_reserves_whole_slabs_even_at_partial_depth() {
        // GFX10 reference offsets from larpcity/larp#4123 and skuza-oss/vodka#991.
        // Each slab has a 64 KiB tail and 64 KiB mip 1 before its 256 KiB mip 0.
        for (depth, slabs) in [(8, 1), (17, 2), (32, 2)] {
            let d = Desc {
                dimension: Dimension::Tex3d,
                width: 64,
                height: 64,
                depth,
                mips: 7,
                element_bytes: 4,
                block: 1,
                samples: 1,
                swizzle: Swizzle::SW_64KB_S,
            };
            let l = Layout::new(&d).unwrap();
            assert_eq!(l.first_tail_mip, 2);
            assert_eq!((l.slices, l.slice_size), (slabs, 0x60000));
            assert_eq!(l.size, u64::from(slabs) * 0x60000);
            assert_eq!(l.offset(0, 0, 0, 0).unwrap(), 0x20000);
            assert_eq!(l.offset(0, 0, 0, depth), Err(Error::Invalid));
            let single = Layout::new(&Desc { mips: 1, ..d }).unwrap();
            assert_eq!(single.size, u64::from(slabs) * 0x40000);
            if slabs == 2 {
                assert_eq!(single.offset(0, 0, 0, 16).unwrap(), 0x40000);
                assert_eq!(l.offset(0, 0, 0, 16).unwrap(), 0x80000);
            }
        }
    }

    #[test]
    fn thick_3d_partial_bc_blocks_match_gfx10_at_the_far_corner() {
        // Altroo's addrlib reference on larpcity/larp#4123. Both edges end mid-block.
        let l = Layout::new(&Desc {
            dimension: Dimension::Tex3d,
            width: 61,
            height: 53,
            depth: 31,
            mips: 6,
            element_bytes: 16,
            block: 4,
            samples: 1,
            swizzle: Swizzle::SW_64KB_S,
        })
        .unwrap();
        assert_eq!(l.offset(0, 15, 13, 30).unwrap(), 0x3fee0);
    }

    #[test]
    fn strips_preserve_padding_odd_rows_and_partial_columns() {
        let before = strip_bytes();
        for (dimension, depth) in [(Dimension::Tex2d, 1), (Dimension::Tex3d, 3)] {
            let layout = Layout::new(&Desc {
                dimension,
                width: 137,
                height: 23,
                depth,
                mips: 3,
                element_bytes: 4,
                block: 1,
                samples: 1,
                swizzle: Swizzle::SW_64KB_S,
            })
            .unwrap();
            let src: Vec<_> = (0..layout.size).map(|i| (i ^ (i >> 8)) as u8).collect();
            for mip in 0..3 {
                let m = &layout.mips[mip];
                let pitch = m.width as usize * 4 + 13;
                let slice = pitch * m.height as usize + 7;
                let mut output = vec![0x5a; slice * m.depth as usize];
                let mut expected = output.clone();
                for z in 0..m.depth {
                    for y in 0..m.height {
                        for x in 0..m.width {
                            let t = layout.offset(mip as u32, x, y, z).unwrap() as usize;
                            let l = z as usize * slice + y as usize * pitch + x as usize * 4;
                            expected[l..l + 4].copy_from_slice(&src[t..t + 4]);
                        }
                    }
                }
                layout
                    .detile(&src, mip as u32, 0, &mut output, pitch, slice)
                    .unwrap();
                assert_eq!(output, expected);
            }
        }
        assert!(strip_bytes() > before);
    }

    #[test]
    fn block_log2_matches_block_and_tile_detile_round_trips() {
        for (dim, swizzle, bpe, width, height, depth) in [
            (Dimension::Tex2d, Swizzle::LINEAR, 4, 37, 19, 1),
            (Dimension::Tex2d, Swizzle::SW_64KB_S, 4, 128, 64, 1),
            (Dimension::Tex2d, Swizzle::SW_64KB_D, 16, 64, 32, 1),
            (Dimension::Tex3d, Swizzle::SW_64KB_S, 4, 32, 16, 12),
        ] {
            let layout = Layout::new(&Desc {
                dimension: dim,
                width,
                height,
                depth,
                mips: 2,
                element_bytes: bpe,
                block: 1,
                samples: 1,
                swizzle,
            })
            .unwrap();
            for i in 0..3 {
                assert_eq!(1u32 << layout.block_log2[i], layout.block[i]);
            }
            let row_pitch = width as usize * bpe as usize;
            let depth_pitch = row_pitch * height as usize;
            let linear: Vec<u8> = (0..(depth_pitch * depth as usize))
                .map(|i| ((i * 31 + 7) & 0xff) as u8)
                .collect();
            let mut tiled = vec![0u8; layout.size as usize];
            layout
                .tile(&mut tiled, 0, 0, &linear, row_pitch, depth_pitch)
                .unwrap();
            let mut round = vec![0u8; linear.len()];
            layout
                .detile(&tiled, 0, 0, &mut round, row_pitch, depth_pitch)
                .unwrap();
            assert_eq!(round, linear);
        }
    }

    /// Ported from upstream PR #422 (GPL-3.0-or-later): volume copies with overlapping depth slices must fail.
    #[test]
    fn volume_depth_pitch_must_cover_the_last_active_row() {
        let pixels = [1, 2, 0xcc, 0xcc, 3, 4, 5, 6, 0xcc, 0xcc, 7, 8];
        for swizzle in [Swizzle::LINEAR, Swizzle::SW_4KB_S] {
            let layout = Layout::new(&Desc {
                dimension: Dimension::Tex3d,
                depth: 2,
                width: 2,
                height: 2,
                mips: 2,
                element_bytes: 1,
                block: 1,
                samples: 1,
                swizzle,
            })
            .unwrap();
            let mut tiled = vec![0xaa; layout.size as usize];
            let mut back = [0xcc; 12];
            for pitch in [0, 5] {
                assert_eq!(
                    layout.tile(&mut tiled, 0, 0, &pixels, 4, pitch),
                    Err(Error::TooSmall)
                );
                assert!(tiled.iter().all(|&b| b == 0xaa));
                assert_eq!(
                    layout.detile(&tiled, 0, 0, &mut back, 4, pitch),
                    Err(Error::TooSmall)
                );
                assert_eq!(back, [0xcc; 12]);
            }
            layout.tile(&mut tiled, 0, 0, &pixels, 4, 6).unwrap();
            layout.detile(&tiled, 0, 0, &mut back, 4, 6).unwrap();
            assert_eq!(back, pixels);
            layout.tile(&mut tiled, 1, 0, &[42], 1, 0).unwrap();
            let mut mip = [0];
            layout.detile(&tiled, 1, 0, &mut mip, 1, 0).unwrap();
            assert_eq!(mip, [42]);
        }
    }

    #[test]
    fn fast_detile_from_honors_avx2_and_disable_override() {
        use std::ffi::OsStr;
        assert!(!fast_detile_from(None, false));
        assert!(!fast_detile_from(Some(OsStr::new("1")), false));
        assert!(!fast_detile_from(Some(OsStr::new("0")), true));
        assert!(fast_detile_from(None, true));
        assert!(fast_detile_from(Some(OsStr::new("1")), true));
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_detile_partial_tiles_preserve_256b_padding_and_fallback_cleanly() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let cases = [
            (63u32, 27u32, 4u32, 1u32, Swizzle::SW_64KB_D),
            (63, 32, 4, 1, Swizzle::SW_64KB_D),
            (127, 63, 4, 1, Swizzle::SW_64KB_D),
            (64, 32, 4, 1, Swizzle::SW_64KB_D),
            (128, 64, 4, 1, Swizzle::SW_64KB_D),
            (2039, 1979, 16, 4, Swizzle::SW_64KB_S),
            (2039, 1979, 16, 4, Swizzle::SW_64KB_D),
        ];
        for (w, h, elem_bytes, block, swizzle) in cases {
            let l = Layout::new(&Desc {
                dimension: Dimension::Tex2d,
                width: w,
                height: h,
                depth: 1,
                mips: 1,
                element_bytes: elem_bytes,
                block,
                samples: 1,
                swizzle,
            })
            .unwrap();
            let m = l.mips[0];
            let tiled: Vec<u8> = (0..l.size)
                .map(|i| (i.wrapping_mul(0x9e37_79b9) >> 24) as u8)
                .collect();
            let row_bytes = m.width as usize * elem_bytes as usize;
            let pitch = row_bytes.next_multiple_of(256);
            let len = pitch * m.height as usize;
            let mut fast = vec![0xccu8; len];
            let mut scalar = vec![0xccu8; len];
            let handled = l
                .try_detile_avx2(&tiled, 0, 0, &mut fast, pitch, len)
                .unwrap();
            assert!(handled, "expected AVX2 handling for {w}x{h} {swizzle:?}");
            l.walk::<true>(&tiled, &mut scalar, 0, 0, pitch, len)
                .unwrap();
            assert_eq!(fast, scalar, "mismatch (incl. padding) for {w}x{h} {swizzle:?}");
        }

        // Tiny mip (< 1 full micro-tile) must decline without writing `dst`.
        let tiny = Layout::new(&Desc {
            dimension: Dimension::Tex2d,
            width: 4,
            height: 4,
            depth: 1,
            mips: 1,
            element_bytes: 4,
            block: 1,
            samples: 1,
            swizzle: Swizzle::SW_64KB_D,
        })
        .unwrap();
        let tiled = vec![0x55u8; tiny.size as usize];
        let mut dst = vec![0xccu8; 256 * 4];
        let dst_len = dst.len();
        assert!(!tiny
            .try_detile_avx2(&tiled, 0, 0, &mut dst, 256, dst_len)
            .unwrap());
        assert!(dst.iter().all(|&b| b == 0xcc));
    }

    #[cfg(target_arch = "x86_64")]
    #[test]
    fn avx2_detile_matches_scalar_across_all_modes_and_sizes() {
        if !std::arch::is_x86_feature_detected!("avx2") {
            return;
        }
        let swizzles = [
            Swizzle::SW_256B_S,
            Swizzle::SW_256B_D,
            Swizzle::SW_4KB_S,
            Swizzle::SW_4KB_D,
            Swizzle::SW_64KB_S,
            Swizzle::SW_64KB_D,
        ];
        for swizzle in swizzles {
            for elem_bytes in [1u32, 2, 4, 8, 16] {
                for (w, h, mips, depth) in [
                    (256u32, 256u32, 9u32, 1u32),
                    (128, 64, 7, 1),
                    (73, 39, 7, 2),
                    (17, 5, 4, 1),
                    (3, 19, 3, 1),
                ] {
                    let block = if elem_bytes >= 8 { 4 } else { 1 };
                    let tex_w = w * block;
                    let tex_h = h * block;
                    let max_mips = (32 - w.max(h).leading_zeros()).min(mips);
                    let l = Layout::new(&Desc {
                        dimension: Dimension::Tex2d,
                        width: tex_w,
                        height: tex_h,
                        depth,
                        mips: max_mips,
                        element_bytes: elem_bytes,
                        block,
                        samples: 1,
                        swizzle,
                    })
                    .unwrap();
                    let tiled: Vec<u8> = (0..l.size)
                        .map(|i| (i.wrapping_mul(0x9e37_79b9) >> 24) as u8)
                        .collect();
                    let n = elem_bytes as usize;
                    for slice in 0..l.slices {
                        for (mip, m) in l.mips.iter().enumerate() {
                            let mip = mip as u32;
                            let bytes = m.width as usize * n;
                            let pitch = bytes + 13;
                            let len = (m.height as usize - 1) * pitch + bytes;
                            let mut fast = vec![0xccu8; len];
                            let mut scalar = vec![0xccu8; len];
                            let before = strip_bytes();
                            let handled = l
                                .try_detile_avx2(&tiled, mip, slice, &mut fast, pitch, len)
                                .unwrap();
                            l.walk::<true>(&tiled, &mut scalar, mip, slice, pitch, len)
                                .unwrap();
                            let kind = usize::from(swizzle.display());
                            let expect_fast = !(elem_bytes == 1 && swizzle.display())
                                && m.tail.is_none_or(|t| {
                                    MicroTileKernel::pick(kind, elem_bytes).is_some_and(
                                        |(_, mw, mh)| t.x.is_multiple_of(mw) && t.y.is_multiple_of(mh),
                                    )
                                })
                                && MicroTileKernel::pick(kind, elem_bytes)
                                    .is_some_and(|(_, mw, mh)| m.width >= mw && m.height >= mh);
                            assert_eq!(
                                handled, expect_fast,
                                "dispatch mismatch {swizzle:?} b={elem_bytes} {w}x{h} d={depth} mip={mip}"
                            );
                            if handled {
                                assert!(strip_bytes() > before);
                                assert_eq!(
                                    fast, scalar,
                                    "data/padding mismatch {swizzle:?} b={elem_bytes} {w}x{h} d={depth} mip={mip}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
