//! Clear selected attachments and retain the engine's per-pass tracking.
//! The list is acquired after the pending transitions have been scheduled.
use super::*;

const COLOURS: usize = 0x12640;
const DEPTH: usize = 0x12680;
const META: usize = 0xa943ac0;
const ALL: [u16; 3] = [u16::MAX; 3];
type Range = [u16; 3];

struct Attachment {
    view: Context,
    texture: Context,
    meta: Context,
    range: Range,
}
impl Attachment {
    fn read(view: usize, img: Context) -> Option<Self> {
        if view == 0 {
            return None;
        }
        let view = Context(view);
        let texture = Context(view.get(8));
        if texture.0 == 0 {
            return None;
        }
        let index = texture.get::<u16>(0x12).wrapping_sub(1);
        if index >= img.get::<u16>(META - 8) {
            return None;
        }
        let table = Context(img.get(META));
        if table.0 == 0 {
            return None;
        }
        let meta = Context(table.get(index as usize * 8));
        if meta.0 == 0 {
            return None;
        }
        Some(Self {
            view,
            texture,
            meta,
            range: view.get(0x18),
        })
    }

    fn values(&self) -> Context {
        Context(self.meta.0 + 0x84 + 96 * usize::from(self.meta.get::<u16>(0x80)))
    }

    fn colour(&self, list: List) {
        let color = self.values().0 as *const [f32; 4];
        invoke!(list.slot(52),(usize,u64,*const [f32;4],u32,usize)->(),list.0,self.view.get(0x20),color,0,0);
    }

    fn depth(&self, list: List, mask: u32) {
        let values = self.values();
        invoke!(list.slot(51),(usize,u64,u32,f32,u8,u32,usize)->(),list.0,self.view.get(0x20),mask,values.get(0),values.get(4),0,0);
    }

    fn current(&self, ctx: Context, mut range: Range) {
        invoke!(helper(0x4dbd6c0),(usize,u8,usize,*mut u16,u16,u8)->(),ctx.0,0,self.texture.0,range.as_mut_ptr(),0x11d,0);
    }

    fn pending(&self, ctx: Context, mut range: Range) {
        let owner = ctx.get::<u32>(0x12194);
        let mut arg = range;
        invoke!(helper(0x4dbd700),(usize,u8,usize,*mut u16,u16)->(),ctx.0,0,self.texture.0,arg.as_mut_ptr(),0x11d);
        let mut expanded = [0u16; 3];
        invoke!(helper(0x4dbe170),(*mut u16,*mut u16,usize)->(),range.as_mut_ptr(),expanded.as_mut_ptr(),self.texture.0);
        let base = self.states(ctx);
        subresources(expanded, |index, _, _| {
            base.set(index * 8, 0x1000001du32);
            base.set(index * 8 + 4, owner);
        });
    }

    fn states(&self, ctx: Context) -> Context {
        let bank = ctx.get::<u32>(0x12190) as usize;
        Context(self.meta.0 + 0x84 + bank * usize::from(self.meta.get::<u16>(0x80)) * 8)
    }

    fn prepare(&self, ctx: Context) {
        ctx.set(abi::GRAPHICS_ACTIVE, 1u8);
        if ctx.get::<u8>(0x1220c) != 1 {
            return;
        }
        let base = self.states(ctx);
        let owner = ctx.get::<u32>(0x12194);
        if self.meta.get::<u16>(0x80) == 1 {
            if base.get::<u32>(4) == owner {
                self.current(ctx, ALL);
            } else {
                self.pending(ctx, ALL);
            }
            return;
        }
        let mut range = self.range;
        let mut expanded = [0u16; 3];
        invoke!(helper(0x4dbe210),(*mut u16,*mut u16,usize)->(),range.as_mut_ptr(),expanded.as_mut_ptr(),self.texture.0);
        let local = |i: usize| base.get::<u32>(i * 8 + 4) == owner;
        let mut seen = 0;
        subresources(expanded, |i, _, _| seen |= if local(i) { 1 } else { 2 });
        match seen {
            1 => self.current(ctx, self.range),
            2 => self.pending(ctx, self.range),
            3 => {
                // Close pending transitions first. Re-read ownership for
                // the second pass because the first one can claim entries.
                subresources(expanded, |i, mip, layer| {
                    if !local(i) {
                        self.pending(
                            ctx,
                            [
                                layer << 5 | (expanded[0] & 16) | mip,
                                0x21 | (expanded[1] & 16),
                                expanded[2],
                            ],
                        );
                    }
                });
                subresources(expanded, |i, mip, layer| {
                    if local(i) {
                        self.current(ctx, [layer << 5 | mip, 0x21, expanded[2] & 0xf000]);
                    }
                });
            }
            _ => {}
        }
    }

    fn finish(&self, ctx: Context, usage: u16) {
        let mut range = self.range;
        invoke!(helper(0x4da9b00),(u32,u32,usize,*mut u16,u16)->(),
                ctx.get(0x12190),ctx.get(0x12194),self.texture.0,range.as_mut_ptr(),usage);
        let mut range = self.range;
        invoke!(helper(0x4dbe2f0),(usize,usize,*mut u16,u16)->(),ctx.0,self.texture.0,range.as_mut_ptr(),usage);
    }
}

fn subresources([start, len, layout]: Range, mut visit: impl FnMut(usize, u16, u16)) {
    let pitch = usize::from(layout >> 12);
    for layer in (start >> 5)..(start >> 5) + (len >> 5) {
        for mip in (start & 15)..(start & 15) + (len & 15) {
            visit(usize::from(layer) * pitch + usize::from(mip), mip, layer);
        }
    }
}

pub(super) extern "system" fn targets(ctx: usize, mask: u32, depth: u8, stencil: u8) {
    record(Site::Clear);
    clear(Context(ctx), image(), mask, depth, stencil);
}

fn clear(ctx: Context, img: Context, mask: u32, depth: u8, stencil: u8) {
    let n = ctx.get::<u32>(0x1268c).min(8);
    let colours: [Option<Attachment>; 8] = std::array::from_fn(|i| {
        if i >= n as usize || mask & (1 << i) == 0 {
            return None;
        }
        let view = Attachment::read(ctx.get(COLOURS + i * 8), img)?;
        view.prepare(ctx);
        Some(view)
    });
    let count = colours.iter().flatten().count();
    let ds = if depth | stencil != 0 {
        Attachment::read(ctx.get(DEPTH),img).and_then(|view| {
            let has_stencil=matches!(view.texture.get::<u8>(0x3f),0x14|0x76);
            let flags=u32::from(depth!=0) | (u32::from(stencil!=0 && has_stencil)<<1);
            if flags==0 {return None;}
            ctx.set(abi::GRAPHICS_ACTIVE,1u8);
            let mut range=view.range;
            invoke!(helper(0x4dbce00),(usize,u8,usize,*mut u16,u16)->(),ctx.0,0,view.texture.0,range.as_mut_ptr(),0x11e);
            Some((view,flags))
        })
    } else {
        None
    };
    if count == 0 && ds.is_none() {
        return;
    }
    let block = Block::graphics(ctx.0);
    let list = block.list();
    block.flush_for_work();
    // The Jaxe driver hint for three or more targets is a no-op.
    for view in colours.iter().flatten() {
        view.colour(list);
    }
    if let Some((view, flags)) = &ds {
        view.depth(list, *flags);
    }
    for view in colours.iter().flatten() {
        view.finish(ctx, 0x10e);
    }
    if let Some((view, _)) = ds {
        view.finish(ctx, 0x10f);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subset_uses_full_mip_stride_and_skips_empty_layers() {
        let mut ids = Vec::new();
        subresources([0x41, 0x42, 0x5000], |i, _, _| ids.push(i));
        subresources([0, 2, 0x5000], |i, _, _| ids.push(i));
        assert_eq!(ids, [11, 12, 16, 17]);
    }
}
