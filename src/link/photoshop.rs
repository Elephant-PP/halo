//! Photoshop：透過官方的 COM 自動化介面讀寫前景色。只連接已經開啟的 PS，不會自行啟動它。

use crate::{color::{hex, parse_hex, Rgb}, win::wide};
use std::{ffi::c_void, mem, ptr};
use windows_sys::{
    core::{BSTR, GUID, HRESULT, PCWSTR},
    Win32::{
        Foundation::{SysAllocString, SysStringLen},
        System::{
            Com::{CLSIDFromProgID, CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED, DISPATCH_PROPERTYGET, DISPATCH_PROPERTYPUT, DISPPARAMS, EXCEPINFO},
            Ole::{GetActiveObject, DISPID_PROPERTYPUT},
            Variant::{VariantClear, VARIANT, VT_BSTR, VT_DISPATCH},
        },
    },
};

#[repr(C)]
struct Vtbl {
    query: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    _type_info: [usize; 2],
    ids: unsafe extern "system" fn(*mut c_void, *const GUID, *const PCWSTR, u32, u32, *mut i32) -> HRESULT,
    invoke: unsafe extern "system" fn(*mut c_void, i32, *const GUID, u32, u16, *const DISPPARAMS, *mut VARIANT, *mut EXCEPINFO, *mut u32) -> HRESULT,
}

const IID_IDISPATCH: GUID = GUID::from_u128(0x00020400_0000_0000_c000_000000000046);
const IID_NULL: GUID = GUID::from_u128(0);

struct Var(VARIANT);
impl Var {
    fn empty() -> Self {
        Self(unsafe { mem::zeroed() })
    }
    fn text(s: &str) -> Self {
        let mut v = Self::empty();
        unsafe {
            v.0.Anonymous.Anonymous.vt = VT_BSTR;
            v.0.Anonymous.Anonymous.Anonymous.bstrVal = SysAllocString(wide(s).as_ptr());
        }
        v
    }
    fn object(o: &Object) -> Self {
        let mut v = Self::empty();
        unsafe {
            (o.vt().add_ref)(o.0); // VariantClear 會釋放一次
            v.0.Anonymous.Anonymous.vt = VT_DISPATCH;
            v.0.Anonymous.Anonymous.Anonymous.pdispVal = o.0 as _;
        }
        v
    }
    fn as_text(&self) -> Option<String> {
        unsafe {
            let i = &self.0.Anonymous.Anonymous;
            let s: BSTR = i.Anonymous.bstrVal;
            (i.vt == VT_BSTR && !s.is_null())
                .then(|| String::from_utf16_lossy(std::slice::from_raw_parts(s, SysStringLen(s) as usize)))
        }
    }
}
impl Drop for Var {
    fn drop(&mut self) {
        unsafe { VariantClear(&mut self.0) };
    }
}

struct Object(*mut c_void);
impl Object {
    fn vt(&self) -> &Vtbl {
        unsafe { &**(self.0 as *const *const Vtbl) }
    }

    fn id(&self, name: &str) -> Result<i32, HRESULT> {
        let (n, mut id) = (wide(name), 0);
        let hr = unsafe { (self.vt().ids)(self.0, &IID_NULL, &n.as_ptr(), 1, 0x400, &mut id) };
        if hr < 0 { Err(hr) } else { Ok(id) }
    }

    fn get(&self, name: &str) -> Result<Var, HRESULT> {
        let (id, mut out) = (self.id(name)?, Var::empty());
        let hr = unsafe {
            (self.vt().invoke)(self.0, id, &IID_NULL, 0x400, DISPATCH_PROPERTYGET, &mem::zeroed(), &mut out.0, ptr::null_mut(), ptr::null_mut())
        };
        if hr < 0 { Err(hr) } else { Ok(out) }
    }

    fn child(&self, name: &str) -> Result<Object, HRESULT> {
        let v = self.get(name)?;
        unsafe {
            let i = &v.0.Anonymous.Anonymous;
            let p = i.Anonymous.pdispVal as *mut c_void;
            if i.vt != VT_DISPATCH || p.is_null() {
                return Err(-1);
            }
            let o = Object(p);
            (o.vt().add_ref)(p); // `v` 釋放時會扣掉它自己的那一次
            Ok(o)
        }
    }

    fn put(&self, name: &str, value: Var) -> Result<(), HRESULT> {
        let id = self.id(name)?;
        let mut named = DISPID_PROPERTYPUT;
        let mut arg = value;
        let p = DISPPARAMS { rgvarg: &mut arg.0, rgdispidNamedArgs: &mut named, cArgs: 1, cNamedArgs: 1 };
        let hr = unsafe {
            (self.vt().invoke)(self.0, id, &IID_NULL, 0x400, DISPATCH_PROPERTYPUT, &p, ptr::null_mut(), ptr::null_mut(), ptr::null_mut())
        };
        if hr < 0 { Err(hr) } else { Ok(()) }
    }
}
impl Drop for Object {
    fn drop(&mut self) {
        unsafe { (self.vt().release)(self.0) };
    }
}

/// 在所屬執行緒上初始化 COM；必須比物件活得久，所以放在結構最後一欄。
struct Com;
impl Com {
    fn new() -> Self {
        unsafe { CoInitializeEx(ptr::null(), COINIT_MULTITHREADED as u32) };
        Self
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

pub struct Photoshop {
    app: Object,
    _com: Com,
}

impl Photoshop {
    pub fn attach() -> Result<Self, String> {
        let com = Com::new();
        unsafe {
            let mut id = mem::zeroed();
            if CLSIDFromProgID(wide("Photoshop.Application").as_ptr(), &mut id) < 0 {
                return Err(tr!("没有安装 Photoshop").into());
            }
            let mut unk = ptr::null_mut();
            if GetActiveObject(&id, ptr::null_mut(), &mut unk) < 0 || unk.is_null() {
                return Err(tr!("Photoshop 未运行。如果它以管理员身份运行，取色器也需要以管理员身份运行").into());
            }
            let unk = Object(unk);
            let mut disp = ptr::null_mut();
            if (unk.vt().query)(unk.0, &IID_IDISPATCH, &mut disp) < 0 {
                return Err(tr!("无法与 Photoshop 通信").into());
            }
            Ok(Self { app: Object(disp), _com: com })
        }
    }

    pub fn get(&self) -> Result<Option<Rgb>, HRESULT> {
        Ok(self.app.child("ForegroundColor")?.child("RGB")?.get("HexValue")?.as_text().and_then(|s| parse_hex(&s)))
    }

    pub fn set(&self, rgb: Rgb) -> Result<(), HRESULT> {
        // PS 給的是顏色的副本，改完要整個設回去才會生效
        let color = self.app.child("ForegroundColor")?;
        color.child("RGB")?.put("HexValue", Var::text(&hex(rgb)[1..]))?;
        self.app.put("ForegroundColor", Var::object(&color))
    }
}

/// PS 正在顯示對話框或忙碌，不是真的斷線。
pub fn busy(hr: HRESULT) -> bool {
    matches!(hr as u32, 0x8001_0001 | 0x8001_010A)
}
