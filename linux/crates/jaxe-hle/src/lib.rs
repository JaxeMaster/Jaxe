mod host;
mod fly;
pub use jaxe_gpu::frames_begun;

pub mod exit_sign;
pub mod modules;
mod registry;
pub mod runtime;
pub mod settings;
pub mod slot2;
mod title_thread;

pub use host::HostPolicy;
pub use modules::dstorage::destinations::register_pager_allocations;
pub use modules::dstorage::pager_allocations::{
    PagerAllocation, PagerAllocationHold, PagerAllocations,
};
pub use modules::gameinput::request_input_poll;
pub use modules::bink::play_opening_movies;
pub use registry::{HleExport, HleModule, registry};
pub use jaxe_gpu::console;

pub use jaxe_gpu::um::require as require_unified_memory;


/// How many DirectStorage address destinations inside the registered pager arena were held, and
/// how many were refused (in no live hand-out whole: the request fails), since the start.
pub fn dstorage_pager_leases() -> [u64; 2] {
    modules::dstorage::destinations::pager_leases()
}

/// How many landings and how many hand-out returns in the NV05 pager arena (window A) were told at
/// its twin (window B) too, since the start: zeros when the pager is not replaced or has no twin.
pub fn dstorage_pager_twin_notices() -> [u64; 2] {
    modules::dstorage::destinations::pager_twin_notices()
}

/// How many DirectStorage destinations given in the NV05 pager's window B were written at their
/// window-A twin.
pub fn dstorage_pager_cpu_views() -> u64 {
    modules::dstorage::destinations::pager_cpu_views()
}


use jaxe_loader::{ImportResolver, Provenance, Resolution};
use jaxe_pe::ImportSymbol;

#[derive(Debug, Default)]
pub struct HleResolver {
    pub host: HostPolicy,
}

impl HleResolver {
    pub fn new(host: HostPolicy) -> Self {
        HleResolver { host }
    }

    pub fn classify(&self, dll: &str, symbol: &ImportSymbol) -> Option<Provenance> {
        match self.resolve(dll, symbol) {
            Resolution::Found { provenance, .. } => Some(provenance),
            Resolution::Missing => None,
        }
    }

    pub fn classify_by_policy(&self, dll: &str, symbol: &ImportSymbol) -> Option<Provenance> {
        if registry::lookup(dll, &symbol.to_string()).is_some() {
            return Some(Provenance::Hle);
        }
        self.host.allows(dll).then_some(Provenance::Host)
    }
}

impl ImportResolver for HleResolver {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        if let Some(address) = registry::lookup(dll, &symbol.to_string()) {
            return Resolution::Found {
                address,
                provenance: Provenance::Hle,
            };
        }
        Resolution::Missing
    }
}
