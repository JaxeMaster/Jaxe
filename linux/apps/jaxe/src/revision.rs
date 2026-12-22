include!(concat!(env!("OUT_DIR"), "/git.rs"));

pub const SHORT: &str = GIT_HASH;
pub const COMMIT: &str = GIT_COMMIT;
pub const DIRTY: Option<bool> = GIT_DIRTY;
