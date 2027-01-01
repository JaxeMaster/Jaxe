//! Copy requests use an engine resource plus either byte offsets or a
//! subresource and box. Convert to the ordered Jaxe list's copy methods.
use super::*;

const TEXTURE: u16 = 0x980;
const WHOLE: u32 = u32::MAX;

#[derive(Clone, Copy)]
pub(super) struct Resource(pub(super) Context);

impl Resource {
    pub(super) fn handle(self) -> usize {
        self.0.get(0x20)
    }
    fn flags(self) -> u16 {
        self.0.get(0x10)
    }
    pub(super) fn base(self) -> u64 {
        if self.flags() & 0x2040 != 0 {
            u64::from(self.0.get::<u32>(0x14))
        } else {
            0
        }
    }
    fn len(self) -> u64 {
        u64::from(self.0.get::<u32>(8)) * u64::from(self.0.get::<u16>(12) & 0xfff)
    }
    fn format(self) -> u8 {
        self.0.get(0x3f)
    }
    fn linear(self) -> bool {
        let kind = self.0.get::<u16>(14);
        (kind == 0x100 || kind & 0x200 != 0) && matches!((self.flags() >> 3) & 3, 1 | 2)
    }
    fn extent(self, sub: u32) -> [u16; 3] {
        let mut out = [0u16; 3];
        invoke!(helper(0x4da9b70),(*mut u16,usize,u32)->(),out.as_mut_ptr(),self.0.0,sub);
        out
    }
    fn location(self, mut extent: [u16; 3], mip: u32, layer: u32, plane: u32) -> Location {
        let mut out = Location::default();
        invoke!(helper(0x555e9e0),(*mut Location,*mut u16,u32,u32,u32,usize)->(),&mut out,extent.as_mut_ptr(),mip,layer,plane,self.0.0);
        out
    }
}

// Matches the 48-byte D3D12 texture copy location read by list::noted.
#[repr(C)]
#[derive(Default, Debug)]
struct Location {
    resource: usize,
    kind: u32,
    pad: u32,
    offset: u64,
    format: u32,
    width: u32,
    height: u32,
    depth: u32,
    pitch: u32,
    tail: u32,
}
const _: () = assert!(size_of::<Location>() == 48);
impl Location {
    fn sub(resource: usize, index: u32) -> Self {
        Self {
            resource,
            offset: if index == WHOLE { 0 } else { index.into() },
            ..Self::default()
        }
    }
}

impl List {
    pub(super) fn buffer(self, dst: usize, at: u64, src: usize, from: u64, len: u64) {
        invoke!(self.slot(15),(usize,usize,u64,usize,u64,u64)->(),self.0,dst,at,src,from,len);
    }
    fn whole(self, dst: usize, src: usize, flags: u32) {
        invoke!(self.slot(86),(usize,usize,usize,u32)->(),self.0,dst,src,flags);
    }
    fn region(self, dst: &Location, at: [u32; 3], src: &Location, bounds: Option<&[u32; 6]>) {
        let p = bounds.map_or(std::ptr::null(), std::ptr::from_ref);
        invoke!(self.slot(85),(usize,*const Location,u32,u32,u32,*const Location,*const [u32;6],u32)->(),
            self.0,dst,at[0],at[1],at[2],src,p,0);
    }
}

pub(super) extern "system" fn in_place(ctx: usize, target: usize) {
    record(Site::CopyInPlace);
    let block = Block::graphics(ctx);
    let list = block.list();
    let resource = Resource(Context(Context(target).get(8))).handle();
    block.flush(false);
    list.whole(resource, resource, 16);
}

pub(super) extern "system" fn copy(base: usize, destination: usize, source: usize) {
    record(Site::Copy);
    let block = Block::new(base, false);
    let list = block.list();
    let (to, from) = (Context(destination), Context(source));
    let upload = from.get::<u32>(0) == 1;
    let src = Resource(Context(from.get(8)));
    let dst = Resource(Context(to.get(8)));
    let src_handle = if upload { 0 } else { src.handle() };
    let dst_handle = dst.handle();
    block.flush(false);
    if upload {
        if dst.flags() & 0x1f80 == TEXTURE {
            texture_upload(block, list, to, from, dst, dst_handle);
        } else {
            buffer_upload(block, list, to, from, dst, dst_handle);
        }
    } else if src.flags() & 0x1f80 == TEXTURE {
        let a = to.get::<u32>(0x38);
        let b = from.get::<u32>(0x38);
        let bounds = from.get::<[u32; 6]>(0x20);
        let region = (bounds[..3] != bounds[3..]).then_some(&bounds);
        let xy = [to.get(0x20), to.get(0x24), 0];
        if src.format() != dst.format() || src.linear() || dst.linear() {
            let shape = src.extent(b);
            let dest = dst.extent(a);
            for plane in 0..=u32::from((shape[1] >> 4) & 1) {
                for layer in 0..u32::from(shape[1] >> 5) {
                    for mip in 0..u32::from(shape[1] & 15) {
                        let s = src.location(shape, mip, layer, plane);
                        let d = dst.location(dest, mip, layer, plane);
                        list.region(&d, xy, &s, region);
                    }
                }
            }
        } else if src_handle != dst_handle && (a == WHOLE || b == WHOLE) {
            list.whole(dst_handle, src_handle, 0);
        } else {
            list.region(
                &Location::sub(dst_handle, a),
                xy,
                &Location::sub(src_handle, b),
                region,
            );
        }
    } else {
        let at = to.get::<u64>(16);
        let start = from.get::<u64>(16);
        let mut bytes = from.get::<u64>(24);
        if bytes == u64::MAX {
            bytes = src
                .len()
                .saturating_sub(start)
                .min(dst.len().saturating_sub(at));
        }
        let (Some(at), Some(start)) = (dst.base().checked_add(at), src.base().checked_add(start)) else {
            return;
        };
        if bytes != 0 && at.checked_add(bytes).is_some() && start.checked_add(bytes).is_some() {
            list.buffer(dst_handle, at, src_handle, start, bytes);
        }
    }
}

// The allocator holds large uploads until unmap and release. Small ones
// use the frame arena and return through its matching finish helper.
#[repr(C, align(16))]
struct Mapping([usize; 8]);
impl Mapping {
    fn open(owner: Resource, texture: bool) -> Option<Self> {
        let mut map = Self([0; 8]);
        map.0[6] = owner.0.0;
        map.0[7] = 2usize << 32;
        if texture {
            map.0[5] = 1usize << 32;
        }
        let ok = invoke!(helper(0x5121690),(*mut Self)->u8,&mut map);
        (ok != 0).then_some(map)
    }
    fn close(&mut self) {
        invoke!(helper(0x4e8abe0),(*mut Self)->(),self);
    }
}
fn release(r: Resource) {
    invoke!(Context(r.0.get(0)).get(0),(usize,u32)->(),r.0.0,1);
}
fn stage(block: Block, bytes: u32, alignment: u32) -> usize {
    invoke!(helper(0x4d9f3e0),(usize,u32,u32)->usize,block.owner(),bytes,alignment)
}
fn finish(block: Block, p: usize) {
    invoke!(helper(0x4da9f50),(usize,usize)->(),block.owner(),p);
}
fn fill(dst: usize, src: usize, len: usize) {
    if len != 0 {
        // SAFETY: fresh mapped staging memory and the caller's live source
        // cover this row. The arena and the source never overlap.
        unsafe { std::ptr::copy_nonoverlapping(src as *const u8, dst as *mut u8, len) };
    }
}

fn buffer_upload(
    block: Block,
    list: List,
    to: Context,
    from: Context,
    dst: Resource,
    handle: usize,
) {
    // Both allocators take a u32. Never allocate a truncated length and
    // then copy the original number of bytes into that allocation.
    let len = from.get::<u64>(16);
    let Ok(size) = u32::try_from(len) else { return };
    let data = from.get::<usize>(8);
    let Some(at) = dst.base().checked_add(to.get::<u64>(16)) else { return };
    if size == 0 || data == 0 || data.checked_add(size as usize).is_none() || at.checked_add(len).is_none() {
        return;
    }
    let img = image();
    if size < img.get::<u32>(0x75df1cc) {
        let p = stage(block, size, 16);
        if p == 0 {
            return;
        }
        if let Some(offset) = (p as u64).checked_sub(img.get(0x75df1b8)) {
            fill(p, data, size as usize);
            list.buffer(handle, at, img.get(abi::ARGUMENT_ARENA), offset, len);
        }
        finish(block, p);
    } else {
        let obj = invoke!(helper(0xad0ad0),(u32,u32,u32,usize,u32,u8,u8,u8,usize)->usize,
            size,1,2,0,0x100,1,0x27,0,0);
        if obj == 0 {
            return;
        }
        let tmp = Resource(Context(obj));
        if let Some(mut map) = Mapping::open(tmp, false) {
            let mapped = map.0[0];
            if mapped != 0 {
                fill(mapped, data, size as usize);
            }
            map.close();
            if mapped != 0 {
                list.buffer(handle, at, tmp.handle(), tmp.base(), len);
            }
        }
        release(tmp);
    }
}

fn texture_upload(
    block: Block,
    list: List,
    to: Context,
    from: Context,
    dst: Resource,
    handle: usize,
) {
    let [x, y, z, right, bottom, back] = to.get::<[u32; 6]>(0x20);
    let row = from.get::<u32>(24);
    let pitch = (u64::from(row) + 255) & !255;
    let data = from.get::<usize>(8);
    if data == 0 || row == 0 || pitch > u64::from(u32::MAX) || x >= right || y >= bottom || z >= back {
        return;
    }
    let (width, height, depth) = (right - x, bottom - y, back - z);
    let rows = u64::from(height) * u64::from(depth);
    let Some(bytes) = rows.checked_mul(pitch).filter(|&n| n <= isize::MAX as u64) else {
        return;
    };
    if data.checked_add((rows * u64::from(row)) as usize).is_none() {
        return;
    }
    let img = image();
    let target = Location {
        resource: handle,
        offset: u64::from(to.get::<u32>(0x38)),
        ..Location::default()
    };
    let upload = |p: usize, resource: usize, offset: u64| {
        for i in 0..rows as usize {
            fill(
                p + i * pitch as usize,
                data + i * row as usize,
                row as usize,
            );
        }
        let location = Location {
            resource,
            kind: 1,
            offset,
            format: dst.format().into(),
            width,
            height,
            depth,
            pitch: pitch as u32,
            ..Location::default()
        };
        list.region(&target, [x, y, z], &location, None);
    };
    if bytes < u64::from(img.get::<u32>(0x75df1cc)) {
        let p = stage(block, bytes as u32, 256);
        if p == 0 {
            return;
        }
        if let Some(offset) = (p as u64).checked_sub(img.get(0x75df1b8)) {
            upload(p, img.get(abi::ARGUMENT_ARENA), offset);
        }
        finish(block, p);
    } else {
        let mut layout = dst.0.get::<[u8; 14]>(0x38);
        layout[8] = 0;
        let mut options = [0u64; 2];
        let obj = invoke!(helper(0x5204e60),(usize,*mut u8,u8,u32,usize,u32,u8,*mut u64,usize,usize)->usize,
            0,layout.as_mut_ptr(),2,2,0,256,1,options.as_mut_ptr(),0,0);
        if obj == 0 {
            return;
        }
        let tmp = Resource(Context(obj));
        let Some(mut map) = Mapping::open(tmp, true) else {
            release(tmp);
            return;
        };
        if map.0[0] == 0 {
            map.close();
            release(tmp);
            return;
        }
        // Reserve the lifetime record before issuing a transfer that needs it.
        let record = Context(invoke!(helper(0xa618e0),(u32)->usize,4));
        if record.0 == 0 {
            map.close();
            release(tmp);
            return;
        }
        upload(map.0[0], tmp.handle(), tmp.base());
        map.close();
        record.set(0, tmp.handle());
        let addr = if tmp.flags() & 4 == 0 {
            0
        } else {
            invoke!(helper(0x4ecc8f0),(usize)->usize,obj)
        };
        record.set(8, addr);
        record.set(16, tmp.0.get::<u32>(0x14));
        record.set(20, (tmp.flags() & 3) as u8);
        record.set(21, ((tmp.flags() >> 6) & 1) as u8);
        release(tmp);
    }
}
