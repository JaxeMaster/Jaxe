//! Questions to Windows' management service, through COM as `Get-CimInstance` asks them.

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, CoUninitialize,
    EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{
    VARIANT, VT_BOOL, VT_BSTR, VT_EMPTY, VT_I2, VT_I4, VT_NULL, VT_UI1,
};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_E_TIMED_OUT,
    WBEM_FLAG_CONNECT_USE_MAX_WAIT, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_S_TIMEDOUT, WbemLocator,
};
use windows::core::{BSTR, HRESULT, HSTRING, PCWSTR, Result};

/// How long one object may take, in milliseconds.
const PATIENCE: i32 = 20_000;

/// COM on this thread while it is used.
pub struct Com(bool);

impl Com {
    /// As the shell wants it.
    pub fn apartment() -> Self {
        Self::new(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
    }

    fn new(mode: COINIT) -> Self {
        // SAFETY: a successful call is undone once, on the same thread. A thread that has COM in the other mode
        // already works too.
        let result = unsafe { CoInitializeEx(None, mode) };
        debug_assert!(result.is_ok() || result == RPC_E_CHANGED_MODE);
        Self(result.is_ok())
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

pub struct Wmi {
    // Let go before COM is.
    services: IWbemServices,
    _com: Com,
}

/// What one object said, by the names asked for. A missing or empty value is left out.
pub struct Row(Vec<(String, String)>);

impl Row {
    fn get(&self, name: &str) -> Option<&str> {
        let (_, value) = self.0.iter().find(|(key, _)| key == name)?;
        Some(value)
    }

    pub fn has(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    pub fn text(&self, name: &str) -> String {
        self.get(name).unwrap_or_default().to_owned()
    }

    /// 0 when it is not known; 1 for a yes.
    pub fn number(&self, name: &str) -> u64 {
        self.get(name).and_then(|v| v.parse().ok()).unwrap_or(0)
    }

    pub fn count(&self, name: &str) -> u32 {
        self.number(name).try_into().unwrap_or(0)
    }
}

impl Wmi {
    pub fn connect() -> Option<Self> {
        let com = Com::new(COINIT_MULTITHREADED);
        let connect = || -> Result<IWbemServices> {
            let none = BSTR::new();
            // SAFETY: COM is ready on this thread, and all arguments outlive their calls.
            unsafe {
                let locator: IWbemLocator =
                    CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
                let place = BSTR::from(r"ROOT\CIMV2");
                // Without the flag a broken service would never answer; with it that takes two minutes at most.
                let wait = WBEM_FLAG_CONNECT_USE_MAX_WAIT.0;
                let services =
                    locator.ConnectServer(&place, &none, &none, &none, wait, &none, None)?;
                CoSetProxyBlanket(
                    &services,
                    RPC_C_AUTHN_WINNT,
                    RPC_C_AUTHZ_NONE,
                    PCWSTR::null(),
                    RPC_C_AUTHN_LEVEL_CALL,
                    RPC_C_IMP_LEVEL_IMPERSONATE,
                    None,
                    EOAC_NONE,
                )?;
                Ok(services)
            }
        };
        let services = connect().ok()?;
        Some(Self {
            services,
            _com: com,
        })
    }

    /// The objects of a class. The whole class is asked for when the service rejects the properties or has no answer
    /// for them. `None` when that fails too.
    pub fn rows(&self, class: &str, properties: &[&str], filter: &str) -> Option<Vec<Row>> {
        let ask = |what: &str| {
            let filter = if filter.is_empty() {
                String::new()
            } else {
                format!(" WHERE {filter}")
            };
            self.ask(&format!("SELECT {what} FROM {class}{filter}"), properties)
        };
        match ask(&properties.join(", ")) {
            Ok(rows) if !rows.is_empty() => Some(rows),
            _ => ask("*").ok(),
        }
    }

    fn ask(&self, query: &str, properties: &[&str]) -> Result<Vec<Row>> {
        // SAFETY: COM is ready on this thread, and all arguments outlive their calls.
        unsafe {
            let found = self.services.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(query),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )?;
            let mut rows = vec![];
            loop {
                let mut next = [None];
                let mut count = 0;
                let result = found.Next(PATIENCE, &mut next, &mut count);
                result.ok()?;
                // A success code, but what was read so far is not the whole answer.
                if result.0 == WBEM_S_TIMEDOUT.0 {
                    return Err(HRESULT(WBEM_E_TIMED_OUT.0).into());
                }
                let [Some(object)] = next else {
                    return Ok(rows);
                };
                let value = |name: &&str| Some(((*name).to_owned(), value(&object, name)?));
                rows.push(Row(properties.iter().filter_map(value).collect()));
            }
        }
    }
}

/// A property as text. Numbers of 64 bits come as text anyway, and those of 32 without their sign bit's meaning.
fn value(object: &IWbemClassObject, name: &str) -> Option<String> {
    let mut value = VARIANT::default();
    // SAFETY: the name outlives the call, and each field is only read for its own type.
    unsafe {
        object
            .Get(&HSTRING::from(name), 0, &mut value, None, None)
            .ok()?;
        let inner = &value.Anonymous.Anonymous;
        match inner.vt {
            VT_NULL | VT_EMPTY => None,
            VT_BSTR => Some(inner.Anonymous.bstrVal.to_string()),
            VT_BOOL => Some(u32::from(inner.Anonymous.boolVal.as_bool()).to_string()),
            VT_UI1 => Some(inner.Anonymous.bVal.to_string()),
            VT_I2 => Some((inner.Anonymous.iVal as u16).to_string()),
            VT_I4 => Some((inner.Anonymous.lVal as u32).to_string()),
            _ => None,
        }
    }
}
