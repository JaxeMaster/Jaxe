//! Windows' Background Intelligent Transfer Service, as `Start-BitsTransfer` uses it.

use std::path::Path;

use super::fetch::{Transfer, Transfers};
use super::packages::{Id, Package};

pub struct Bits;

#[cfg(windows)]
mod service {
    use std::ffi::c_void;
    use std::path::Path;

    use windows::Win32::Networking::BackgroundIntelligentTransferService::{
        BG_JOB_PRIORITY_LOW, BG_JOB_STATE_ERROR, BG_JOB_STATE_TRANSFERRED, BG_JOB_TYPE_DOWNLOAD,
        BackgroundCopyManager, IBackgroundCopyJob, IBackgroundCopyManager,
    };
    use windows::Win32::System::Com::{
        CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoSetProxyBlanket, CoTaskMemFree, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_DEFAULT,
        RPC_C_IMP_LEVEL_IMPERSONATE,
    };
    use windows::core::{GUID, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, Result};

    use super::super::fetch::{State, Transfer};
    use super::super::packages::{Id, Package};

    /// How long Windows keeps trying after an error of the network: `-RetryTimeout 86400`.
    const RETRY: u32 = 86_400;

    /// COM on this thread, for as long as this lives. Declared before what uses it, so that it goes last.
    struct Com(bool);

    impl Com {
        fn new() -> Self {
            // SAFETY: undone once in `drop`, and only when it worked.
            Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: belongs to the successful call in `new`.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// The service acts for this user, which it must be allowed to; other programs' default is that it may only know
    /// who asks.
    fn allow<T: Interface>(proxy: T) -> Result<T> {
        const DEFAULT: u32 = u32::MAX;
        // COLE_DEFAULT_PRINCIPAL
        let same = PCWSTR(usize::MAX as *const u16);
        let unknown: IUnknown = proxy.cast()?;
        // SAFETY: a live proxy and documented default values.
        unsafe {
            CoSetProxyBlanket(
                &unknown,
                DEFAULT,
                DEFAULT,
                same,
                RPC_C_AUTHN_LEVEL_DEFAULT,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )?;
        }
        Ok(proxy)
    }

    fn manager() -> Result<IBackgroundCopyManager> {
        // SAFETY: every caller holds a `Com`.
        allow(unsafe { CoCreateInstance(&BackgroundCopyManager, None, CLSCTX_LOCAL_SERVER)? })
    }

    /// A text that COM allocated, freed here.
    fn take(text: PWSTR) -> String {
        // SAFETY: a zero-terminated text of the service, which the caller has to free.
        unsafe {
            let copy = text.to_string().unwrap_or_default();
            CoTaskMemFree(Some(text.0 as *const c_void));
            copy
        }
    }

    fn name(id: Id) -> String {
        format!("Jaxe {}", id.name())
    }

    /// `Get-NeuralTransfer`: this user's transfer with this name, of exactly this file. Another install has its own.
    fn job(id: Id, file: &Path) -> Result<Option<(IBackgroundCopyJob, String)>> {
        let file = file.to_string_lossy().replace('/', "\\");
        // SAFETY: calls of the service with live interfaces and buffers of the length they are told.
        unsafe {
            let jobs = allow(manager()?.EnumJobs(0)?)?;
            loop {
                let mut found = [None];
                let mut count = 0;
                if jobs.Next(&mut found, &mut count).is_err() || count == 0 {
                    return Ok(None);
                }
                let Some(job) = found[0].take() else {
                    return Ok(None);
                };
                let job = allow(job)?;
                if !take(job.GetDisplayName()?).eq_ignore_ascii_case(&name(id)) {
                    continue;
                }
                let files = allow(job.EnumFiles()?)?;
                if files.GetCount()? != 1 {
                    continue;
                }
                let mut found = [None];
                files.Next(&mut found, &mut count)?;
                let Some(only) = found[0].take() else {
                    continue;
                };
                let only = allow(only)?;
                if take(only.GetLocalName()?).eq_ignore_ascii_case(&file) {
                    return Ok(Some((job, take(only.GetRemoteName()?))));
                }
            }
        }
    }

    pub fn find(id: Id, file: &Path) -> Result<Option<Transfer>> {
        let _com = Com::new();
        let Some((job, url)) = job(id, file)? else {
            return Ok(None);
        };
        // SAFETY: a live job.
        let (sha, state) = unsafe { (take(job.GetDescription()?), job.GetState()?) };
        let state = match state {
            BG_JOB_STATE_ERROR => State::Failed,
            BG_JOB_STATE_TRANSFERRED => State::Done,
            _ => State::Running,
        };
        Ok(Some(Transfer { url, sha, state }))
    }

    pub fn start(package: &Package, file: &Path) -> Result<()> {
        let _com = Com::new();
        let title = HSTRING::from(name(package.id));
        let mut number = GUID::zeroed();
        let mut job = None;
        // SAFETY: live interfaces, and texts that outlive the calls.
        unsafe {
            manager()?.CreateJob(&title, BG_JOB_TYPE_DOWNLOAD, &mut number, &mut job)?;
            let Some(job) = job else { return Ok(()) };
            let job = allow(job)?;
            let url = HSTRING::from(package.file.url);
            let begin = || {
                job.AddFile(&url, &HSTRING::from(file))?;
                job.SetDescription(&HSTRING::from(package.file.sha))?;
                job.SetPriority(BG_JOB_PRIORITY_LOW)?;
                job.SetNoProgressTimeout(RETRY)?;
                job.Resume()
            };
            begin().inspect_err(|_| {
                let _ = job.Cancel();
            })
        }
    }

    pub fn end(id: Id, file: &Path, complete: bool) -> Result<()> {
        let _com = Com::new();
        let Some((job, _)) = job(id, file)? else {
            return Ok(());
        };
        // SAFETY: a live job.
        unsafe {
            if complete {
                job.Complete()
            } else {
                job.Cancel()
            }
        }
    }
}

#[cfg(windows)]
impl Transfers for Bits {
    fn find(&self, id: Id, file: &Path) -> Option<Transfer> {
        service::find(id, file).ok().flatten()
    }

    fn start(&self, package: &Package, file: &Path) -> Result<(), String> {
        service::start(package, file).map_err(|e| e.message())
    }

    fn complete(&self, id: Id, file: &Path) -> Result<(), String> {
        service::end(id, file, true).map_err(|e| e.message())
    }

    fn cancel(&self, id: Id, file: &Path) -> Result<(), String> {
        service::end(id, file, false).map_err(|e| e.message())
    }
}

/// Elsewhere there is no such service.
#[cfg(not(windows))]
impl Transfers for Bits {
    fn find(&self, _: Id, _: &Path) -> Option<Transfer> {
        None
    }

    fn start(&self, _: &Package, _: &Path) -> Result<(), String> {
        Ok(())
    }

    fn complete(&self, _: Id, _: &Path) -> Result<(), String> {
        Ok(())
    }

    fn cancel(&self, _: Id, _: &Path) -> Result<(), String> {
        Ok(())
    }
}
