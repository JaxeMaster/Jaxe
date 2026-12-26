//! Adapted from LumeGX-RDNA1 v1.0.14, a3f2bbc (GPL-3.0-or-later).
//! Ordinary vertex pipelines use this stage. Emulated meshes emit the same
//! values directly in their unpack vertex shader.
//! The geometry stage for pixel programs on a host without barycentrics (AMD RDNA 1, the
//! RX 5000 cards: `D3D12_OPTIONS3.BarycentricsSupported` is false, and a pixel shader that
//! declares `SV_Barycentrics` or calls `attributeAtVertex` is refused).
//!
//! The console's pixel programs read the barycentrics I and J and, for attributes they
//! interpolate themselves, each vertex's value (P0, P10, P20). On such a host they are
//! translated to read inputs of ours instead ([`super::lower`], `triangle_input` and
//! `vertex_input`):
//!
//! * [`BARY_NAME`]: three weights, one per interpolation mode the program reads. This
//!   stage writes 1 at the triangle's own vertex and 0 at the other two, so the rasterizer,
//!   interpolating them with the input's mode, gives the weights `SV_Barycentrics` would.
//! * [`vertex_copy_name`]: an attribute's value at vertex 1 or 2 of the triangle, a
//!   constant input. This stage writes it at all three vertices; vertex 0's value is the
//!   attribute's own constant input (the provoking vertex's).
//!
//! The stage reads the previous stage's outputs (the translated vertex shader's, or the
//! vertex shader that draws mesh records) and writes the pixel shader's inputs at their
//! registers, with the position and distances the pixel shader does not read (the
//! rasterizer does) at rows after them. The triangle goes out as it came: the same vertex
//! order, so the same provoking vertex and facing.

use super::bitcode::{Attr, Cast, Term, V};
use super::container::SigElement;
use super::shader::{Geometry, Shader};
use crate::ShaderError;
use crate::dxbc::{Container, FourCC};

/// The name of the weights input.
pub const BARY_NAME: &str = "JAXEBARY";

/// The start of the names of the inputs that hold one vertex's value of an attribute.
pub const VERTEX_PREFIX: &str = "JAXEV";

/// The name of the input that holds vertex `k`'s value (1 or 2) of the attribute `name`
/// (its semantic index is the attribute's).
pub fn vertex_copy_name(k: u8, name: &str) -> String {
    format!("{VERTEX_PREFIX}{k}_{name}")
}

/// The scalars a geometry shader may emit per invocation (vertices times output
/// components).
const MAX_SCALARS: u32 = 1024;

/// Whether the translated pixel shader `ps` (a DXIL container) reads inputs that only this
/// stage writes.
pub fn needs_barycentrics_gs(ps: &[u8]) -> bool {
    let Ok(c) = Container::parse(ps) else {
        return false;
    };
    let Some(part) = c.part(FourCC::ISG1) else {
        return false;
    };
    super::signature(part.data).is_ok_and(|inputs| inputs.iter().any(own))
}

/// An input of ours (weights or one vertex's value).
fn own(e: &SigElement) -> bool {
    e.kind == 0 && (e.name == BARY_NAME || e.name.starts_with(VERTEX_PREFIX))
}

/// Where an output's columns come from.
#[derive(Clone, Copy, Debug)]
enum Source {
    /// The previous stage's output (an index into the inputs), at the vertex emitted.
    Pass(usize),
    /// The previous stage's output at vertex `k`, at every vertex emitted.
    Vertex(usize, u32),
    /// 1 in the column of the vertex emitted, else 0.
    Weights,
    /// The primitive's number.
    Primitive,
    Zero,
}

/// The geometry shader (a DXIL container) between the stage before the pixel stage (`prev`,
/// its translated container) and the translated pixel shader `ps` that reads inputs of
/// ours ([`needs_barycentrics_gs`]).
pub fn barycentrics_gs(prev: &[u8], ps: &[u8]) -> Result<Vec<u8>, ShaderError> {
    let sig = |dxil: &[u8], fourcc| -> Result<Vec<SigElement>, ShaderError> {
        let c = Container::parse(dxil)?;
        match c.part(fourcc) {
            Some(part) => super::signature(part.data),
            None => Ok(Vec::new()),
        }
    };
    let mut ps_inputs = sig(ps, FourCC::ISG1)?;
    // The pixel shader's own modes: an output's mode does not change what the pixel shader
    // reads, but a row must hold one mode.
    let modes = Container::parse(ps)?
        .part(FourCC::PSV0)
        .and_then(|p| super::psv_interps(p.data, true));
    for e in &mut ps_inputs {
        let key = match e.row {
            Some(r) => (true, r, e.col, 0),
            None => (false, 0, 0, e.kind),
        };
        e.interp = modes
            .as_ref()
            .and_then(|m| m.get(&key).copied())
            .filter(|&mode| mode != 0)
            .unwrap_or(default_interp(e.kind, e.comp));
    }
    build(sig(prev, FourCC::OSG1)?, &ps_inputs)
}

/// The mode a vertex stage output of this kind and component type gets (as `emit_program`
/// declares a vertex shader's).
fn default_interp(kind: u8, comp: u8) -> u8 {
    match (kind, comp) {
        (3, _) => 4,
        (0 | 6 | 7, 9) => 2,
        (0, _) => 1,
        _ => 0,
    }
}

/// Whether `want` (a pixel input) names `have` (an output of the previous stage).
fn same(want: &SigElement, have: &SigElement) -> bool {
    want.kind == have.kind && want.index == have.index && (want.kind != 0 || want.name.eq_ignore_ascii_case(&have.name))
}

/// [`barycentrics_gs`] from the previous stage's outputs and the pixel shader's inputs.
fn build(mut inputs: Vec<SigElement>, ps_inputs: &[SigElement]) -> Result<Vec<u8>, ShaderError> {
    let unsupported = |what| ShaderError::Unsupported { offset: 0, what };
    if inputs.iter().any(|e| e.row.is_none()) {
        return Err(unsupported("barycentrics stage: a vertex output without a register"));
    }
    for e in &mut inputs {
        e.interp = default_interp(e.kind, e.comp);
        e.usage = (1u8 << e.cols) - 1;
        e.half = false;
    }
    let source = |e: &SigElement| -> Source {
        if e.name == BARY_NAME {
            return Source::Weights;
        }
        if let Some(rest) = e.name.strip_prefix(VERTEX_PREFIX)
            && let Some((k, name)) = rest.split_once('_')
            && let Ok(k @ 1..=2) = k.parse::<u32>()
        {
            let attr = SigElement {
                name: name.into(),
                ..e.clone()
            };
            return match inputs.iter().position(|h| same(&attr, h)) {
                Some(h) => Source::Vertex(h, k),
                None => Source::Zero,
            };
        }
        match inputs.iter().position(|h| same(e, h)) {
            Some(h) => Source::Pass(h),
            None if e.kind == 10 => Source::Primitive,
            None => Source::Zero,
        }
    };
    // The pixel shader's inputs a stage before it writes, at their registers.
    let mut out: Vec<(SigElement, Source)> = Vec::new();
    for e in ps_inputs.iter().filter(|e| matches!(e.kind, 0 | 3 | 4 | 5 | 6 | 7 | 10)) {
        if e.row.is_none() {
            return Err(unsupported("barycentrics stage: a pixel input without a register"));
        }
        let mut o = e.clone();
        o.usage = (1u8 << o.cols) - 1;
        o.half = false;
        out.push((o, source(e)));
    }
    // Then what the rasterizer reads that the pixel shader does not.
    let wanted: Vec<usize> = (0..inputs.len())
        .filter(|&h| matches!(inputs[h].kind, 3 | 4 | 5 | 6 | 7))
        .filter(|&h| !out.iter().any(|(e, _)| e.kind == inputs[h].kind && e.index == inputs[h].index))
        .collect();
    for h in wanted {
        let row = out.iter().filter_map(|(e, _)| e.row).map(|r| r + 1).max().unwrap_or(0);
        let mut o = inputs[h].clone();
        o.row = Some(row);
        o.interp = default_interp(o.kind, o.comp);
        out.push((o, Source::Pass(h)));
    }
    if !out.iter().any(|(e, s)| e.kind == 3 && matches!(s, Source::Pass(_))) {
        return Err(unsupported("barycentrics stage: no position from the vertex stage"));
    }
    if out.iter().any(|(e, _)| e.row.is_some_and(|r| r >= 32)) {
        return Err(unsupported("barycentrics stage: outputs past row 32"));
    }
    let scalars: u32 = out.iter().map(|(e, _)| u32::from(e.cols)).sum();
    if scalars * 3 > MAX_SCALARS {
        return Err(unsupported("barycentrics stage: more output components than a geometry shader emits"));
    }
    // A row holds one interpolation mode; a constant value makes its row constant.
    let flat: Vec<u32> = out.iter().filter(|(e, _)| e.interp == 1).filter_map(|(e, _)| e.row).collect();
    for (e, _) in &mut out {
        if e.row.is_some_and(|r| flat.contains(&r)) {
            e.interp = 1;
        }
    }

    let mut s = Shader::new(false);
    s.geometry = Some(Geometry { max_vertices: 3 });
    s.inputs = inputs;
    s.outputs = out.iter().map(|(e, _)| e.clone()).collect();
    let b = s.entry;
    let (f32t, i32t, void) = (s.t.f32, s.t.i32, s.t.void);
    let primitive = out
        .iter()
        .any(|(_, src)| matches!(src, Source::Primitive))
        .then(|| s.op(b, "primitiveID.i32", Attr::ReadNone, i32t, 108, &[]));
    let stream = s.m.i8(0);
    for vertex in 0..3u32 {
        for (id, (e, src)) in out.iter().enumerate() {
            let float = e.comp == 9;
            for c in 0..e.cols {
                // Column `c` of the output is register column `e.col + c`, which an
                // element of the previous stage holds at its own column of that register.
                let from = |s: &mut Shader, h: usize, at: u32| -> V {
                    let (start, cols, have_float) = (s.inputs[h].col, s.inputs[h].cols, s.inputs[h].comp == 9);
                    let col = e.col + c;
                    if col < start || col >= start + cols {
                        return zero(s, float);
                    }
                    let v = load(s, h, col - start, at);
                    match (have_float, float) {
                        (true, false) => s.m.cast(b, Cast::Bitcast, v, i32t),
                        (false, true) => s.m.cast(b, Cast::Bitcast, v, f32t),
                        _ => v,
                    }
                };
                let value = match *src {
                    Source::Pass(h) => from(&mut s, h, vertex),
                    Source::Vertex(h, k) => from(&mut s, h, k),
                    Source::Weights if float => {
                        let one = if u32::from(c) == vertex { 1f32 } else { 0f32 };
                        s.m.f32(one.to_bits())
                    }
                    Source::Primitive if !float => primitive.expect("made above"),
                    _ => zero(&mut s, float),
                };
                let name = if float { "storeOutput.f32" } else { "storeOutput.i32" };
                let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(c), value];
                s.op(b, name, Attr::NoUnwind, void, 5, &args);
            }
        }
        s.op(b, "emitStream", Attr::NoUnwind, void, 97, &[stream]);
    }
    s.op(b, "cutStream", Attr::NoUnwind, void, 98, &[stream]);
    s.m.terminate(b, Term::Ret);
    Ok(s.finish())
}

fn zero(s: &mut Shader, float: bool) -> V {
    if float { s.m.f32(0) } else { s.m.i32(0) }
}

/// Column `col` of input `id` at vertex `vertex` of the triangle.
fn load(s: &mut Shader, id: usize, col: u8, vertex: u32) -> V {
    let (name, ty) = if s.inputs[id].comp == 9 {
        ("loadInput.f32", s.t.f32)
    } else {
        ("loadInput.i32", s.t.i32)
    };
    let args = [s.m.i32(id as u32), s.m.i32(0), s.m.i8(col), s.m.i32(vertex)];
    let entry = s.entry;
    s.op(entry, name, Attr::ReadNone, ty, 4, &args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(name: &str, index: u32, kind: u8, comp: u8, row: u32, col: u8, cols: u8) -> SigElement {
        SigElement {
            name: name.into(),
            index,
            kind,
            comp,
            interp: 0,
            row: Some(row),
            col,
            cols,
            usage: 0,
            half: false,
        }
    }

    #[test]
    fn names_of_ours_are_found() {
        assert!(own(&el(BARY_NAME, 0, 0, 9, 3, 0, 3)));
        assert!(own(&el(&vertex_copy_name(2, "TEXCOORD"), 4, 0, 9, 4, 0, 2)));
        assert!(!own(&el("TEXCOORD", 4, 0, 9, 4, 0, 2)));
    }

    #[test]
    fn stage_writes_weights_copies_and_position() {
        let vs = vec![
            el("SV_Position", 0, 3, 9, 0, 0, 4),
            el("TEXCOORD", 0, 0, 9, 1, 0, 4),
            el("TEXCOORD", 1, 0, 5, 2, 0, 1),
        ];
        let ps = vec![
            SigElement { interp: 2, ..el("TEXCOORD", 0, 0, 9, 0, 0, 2) },
            SigElement { interp: 1, ..el("TEXCOORD", 1, 0, 5, 1, 0, 1) },
            SigElement { interp: 2, ..el(BARY_NAME, 0, 0, 9, 2, 0, 3) },
            SigElement { interp: 1, ..el(&vertex_copy_name(1, "TEXCOORD"), 1, 0, 5, 3, 0, 1) },
            SigElement { interp: 1, ..el(&vertex_copy_name(2, "TEXCOORD"), 1, 0, 5, 4, 0, 1) },
        ];
        let gs = build(vs, &ps).unwrap();
        let c = Container::parse(&gs).unwrap();
        let outs = super::super::signature(c.part(FourCC::OSG1).unwrap().data).unwrap();
        // The pixel shader's inputs at their registers, then the position.
        let rows: Vec<(String, u32, Option<u32>)> = outs.iter().map(|e| (e.name.clone(), e.index, e.row)).collect();
        assert_eq!(rows[..5], [
            ("TEXCOORD".into(), 0, Some(0)),
            ("TEXCOORD".into(), 1, Some(1)),
            (BARY_NAME.into(), 0, Some(2)),
            (vertex_copy_name(1, "TEXCOORD"), 1, Some(3)),
            (vertex_copy_name(2, "TEXCOORD"), 1, Some(4)),
        ]);
        assert_eq!(outs[5].kind, 3);
        assert_eq!(outs[5].row, Some(5));
        #[cfg(windows)]
        if let Ok(mut v) = super::super::validator::Validator::load(super::super::validator::Validator::default_path().as_deref()) {
            let mut copy = gs.clone();
            v.validate(&mut copy).unwrap();
        }
    }
}
