//! Checked Objective-C messaging for the simulator's private APIs.
//!
//! serve-sim calls private CoreSimulator and SimulatorKit selectors with
//! hand-written signatures; a wrong signature is undefined behaviour. Every
//! call here names the type encoding it expects, and the first call of a
//! selector on a class compares it with what the runtime reports
//! (`method_getTypeEncoding`, or `methodSignatureForSelector:` for the
//! distributed-object proxies SimulatorKit hands out). A mismatch is an
//! error and the message is never sent (task.md, "Porting notes (objc2)").
//!
//! `objc2::msg_send!` is not used for these calls: in debug builds it panics
//! on proxies (their class does not list the forwarded methods) and on nil
//! receivers, and it cannot check a method it cannot find.

use objc2::ffi;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, Bool, Sel};
use std::collections::HashMap;
use std::ffi::{c_char, CStr};
use std::fmt;
use std::sync::Mutex;

/// A private API that is missing or whose signature changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApiError {
    /// What people read in `probe`'s `missing` list, e.g.
    /// `-[SimDevice io]` or `IndigoHIDMessageForButton`.
    pub name: String,
    pub detail: String,
}

impl ApiError {
    pub fn missing(name: impl Into<String>) -> Self {
        ApiError {
            name: name.into(),
            detail: "not found".into(),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.name, self.detail)
    }
}

impl std::error::Error for ApiError {}

/// The parts of a type encoding that matter for a call: frame offsets,
/// type qualifiers (`r`, `n`, `N`, `o`, `O`, `R`, `V`, `A`) and quoted class
/// or field names are dropped.
pub fn normalize_encoding(encoding: &str) -> String {
    split_types(encoding).concat()
}

/// Splits an encoding into one entry per type, without offsets, qualifiers
/// or quoted names.
fn split_types(encoding: &str) -> Vec<String> {
    let mut chars = Vec::with_capacity(encoding.len());
    let mut quoted = false;
    for c in encoding.chars() {
        if c == '"' {
            quoted = !quoted;
        } else if !quoted {
            chars.push(c);
        }
    }
    let mut types = Vec::new();
    let mut i = 0;
    loop {
        while i < chars.len()
            && (chars[i].is_ascii_digit()
                || matches!(chars[i], 'r' | 'n' | 'N' | 'o' | 'O' | 'R' | 'V' | 'A'))
        {
            i += 1;
        }
        if i >= chars.len() {
            return types;
        }
        let start = i;
        i = skip_type(&chars, i);
        types.push(chars[start..i].iter().collect());
    }
}

fn skip_type(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i] == '^' {
        i += 1;
    }
    if i >= chars.len() {
        return i;
    }
    let (open, close) = match chars[i] {
        '{' => ('{', '}'),
        '(' => ('(', ')'),
        '[' => ('[', ']'),
        '@' => {
            // `@?` is a block.
            if chars.get(i + 1) == Some(&'?') {
                return i + 2;
            }
            return i + 1;
        }
        _ => return i + 1,
    };
    let mut depth = 0;
    while i < chars.len() {
        if chars[i] == open {
            depth += 1;
        } else if chars[i] == close {
            depth -= 1;
            if depth == 0 {
                return i + 1;
            }
        }
        i += 1;
    }
    i
}

/// Whether `actual` (from the runtime) satisfies `expected`. In
/// `expected`, `^v` accepts any pointer type and `{Name}` accepts a struct
/// of that name whatever its fields.
pub fn encoding_matches(expected: &str, actual: &str) -> bool {
    let expected = split_types(expected);
    let actual = split_types(actual);
    expected.len() == actual.len()
        && expected.iter().zip(&actual).all(|(e, a)| {
            if e == a {
                return true;
            }
            if e == "^v" {
                return a.starts_with('^');
            }
            if let Some(name) = e.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
                if !name.contains('=') {
                    return a
                        .strip_prefix('{')
                        .and_then(|s| s.split('=').next())
                        .is_some_and(|n| n == name);
                }
            }
            false
        })
}

/// The encoding the runtime reports for `sel` on `receiver` (an object or
/// a class), as `"<return><self><_cmd><args...>"` without offsets.
///
/// # Safety
/// `receiver` must be a valid object or class pointer.
pub unsafe fn runtime_encoding(receiver: *mut AnyObject, sel: Sel) -> Option<String> {
    if receiver.is_null() {
        return None;
    }
    // SAFETY: the caller passes a valid object; object_getClass on a class
    // object answers its metaclass, so class methods are found too.
    let class = unsafe { ffi::object_getClass(receiver) };
    if !class.is_null() {
        // SAFETY: a valid class and a registered selector.
        let method = unsafe { ffi::class_getInstanceMethod(class, sel) };
        if !method.is_null() {
            // SAFETY: a valid method; the string lives as long as the class.
            let types = unsafe { ffi::method_getTypeEncoding(method) };
            if !types.is_null() {
                // SAFETY: a NUL-terminated runtime string.
                return Some(
                    unsafe { CStr::from_ptr(types) }
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    // Proxies forward what their class does not implement; they answer
    // methodSignatureForSelector: for every selector they forward.
    // SAFETY: valid receiver; NSObject and NSProxy both implement it.
    unsafe { proxy_encoding(receiver, sel) }
}

unsafe fn proxy_encoding(receiver: *mut AnyObject, sel: Sel) -> Option<String> {
    let responds = Sel::register(c"respondsToSelector:");
    let signature_sel = Sel::register(c"methodSignatureForSelector:");
    // SAFETY: every object, proxies included, implements these with these
    // signatures (NSObject protocol).
    unsafe {
        let responds_fn: unsafe extern "C" fn(*mut AnyObject, Sel, Sel) -> Bool =
            std::mem::transmute(ffi::objc_msgSend as *const ());
        if !responds_fn(receiver, responds, signature_sel).as_bool() {
            return None;
        }
        let signature_fn: unsafe extern "C" fn(*mut AnyObject, Sel, Sel) -> *mut AnyObject =
            std::mem::transmute(ffi::objc_msgSend as *const ());
        let signature = signature_fn(receiver, signature_sel, sel);
        if signature.is_null() {
            return None;
        }
        let count_fn: unsafe extern "C" fn(*mut AnyObject, Sel) -> usize =
            std::mem::transmute(ffi::objc_msgSend as *const ());
        let string_fn: unsafe extern "C" fn(*mut AnyObject, Sel) -> *const c_char =
            std::mem::transmute(ffi::objc_msgSend as *const ());
        let arg_fn: unsafe extern "C" fn(*mut AnyObject, Sel, usize) -> *const c_char =
            std::mem::transmute(ffi::objc_msgSend as *const ());
        let count = count_fn(signature, Sel::register(c"numberOfArguments"));
        let ret = string_fn(signature, Sel::register(c"methodReturnType"));
        if ret.is_null() {
            return None;
        }
        let mut out = CStr::from_ptr(ret).to_string_lossy().into_owned();
        for index in 0..count {
            let arg = arg_fn(signature, Sel::register(c"getArgumentTypeAtIndex:"), index);
            if arg.is_null() {
                return None;
            }
            out.push_str(&CStr::from_ptr(arg).to_string_lossy());
        }
        Some(out)
    }
}

/// The encoding a protocol declares for an instance method, if any.
pub fn protocol_encoding(protocol: &CStr, sel: Sel) -> Option<String> {
    // SAFETY: a NUL-terminated name.
    let proto: *const AnyProtocol = unsafe { ffi::objc_getProtocol(protocol.as_ptr()) };
    if proto.is_null() {
        return None;
    }
    for required in [true, false] {
        // SAFETY: a valid protocol and selector.
        let desc = unsafe {
            ffi::protocol_getMethodDescription(proto, sel, Bool::new(required), Bool::YES)
        };
        if desc.name.is_some() && !desc.types.is_null() {
            // SAFETY: a NUL-terminated runtime string.
            return Some(
                unsafe { CStr::from_ptr(desc.types) }
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    None
}

/// Verified (class, selector) pairs, so each is checked once per process.
type Verified = HashMap<(usize, Sel), Result<(), ApiError>>;
static VERIFIED: Mutex<Option<Verified>> = Mutex::new(None);

/// The class name for messages, `+[Name sel]` for class receivers.
fn describe(receiver: *mut AnyObject, sel: Sel) -> String {
    if receiver.is_null() {
        return format!("[nil {}]", sel.name().to_string_lossy());
    }
    // SAFETY: a valid object.
    let class = unsafe { ffi::object_getClass(receiver) };
    // SAFETY: class pointers from the runtime are valid.
    let (name, is_meta) = unsafe {
        let class = &*class;
        (
            class.name().to_string_lossy().into_owned(),
            class.is_metaclass(),
        )
    };
    format!(
        "{}[{name} {}]",
        if is_meta { '+' } else { '-' },
        sel.name().to_string_lossy()
    )
}

/// Checks that `sel` on `receiver` has the `expected` encoding (see
/// [`encoding_matches`]). Results are cached per class.
///
/// # Safety
/// `receiver` must be null or a valid object or class pointer.
pub unsafe fn verify(receiver: *mut AnyObject, sel: Sel, expected: &str) -> Result<(), ApiError> {
    if receiver.is_null() {
        return Err(ApiError {
            name: describe(receiver, sel),
            detail: "receiver is nil".into(),
        });
    }
    // SAFETY: valid receiver.
    let class = unsafe { ffi::object_getClass(receiver) } as usize;
    let key = (class, sel);
    let mut cache = VERIFIED.lock().unwrap_or_else(|e| e.into_inner());
    let cache = cache.get_or_insert_with(HashMap::new);
    if let Some(result) = cache.get(&key) {
        return result.clone();
    }
    // SAFETY: valid receiver.
    let result = match unsafe { runtime_encoding(receiver, sel) } {
        None => Err(ApiError {
            name: describe(receiver, sel),
            detail: "not found".into(),
        }),
        Some(actual) if encoding_matches(expected, &actual) => Ok(()),
        Some(actual) => Err(ApiError {
            name: describe(receiver, sel),
            detail: format!(
                "signature changed: expected {}, found {}",
                normalize_encoding(expected),
                normalize_encoding(&actual)
            ),
        }),
    };
    cache.insert(key, result.clone());
    result
}

/// Sends a message after [`verify`]ing its encoding.
///
/// ```ignore
/// let io: *mut AnyObject = send!(device, c"io", "@@:", fn() -> *mut AnyObject, ())?;
/// ```
macro_rules! send {
    ($recv:expr, $sel:expr, $enc:expr, fn($($ty:ty),*) -> $ret:ty, ($($arg:expr),*)) => {{
        let receiver: *mut ::objc2::runtime::AnyObject = $recv;
        let sel = ::objc2::runtime::Sel::register($sel);
        // SAFETY: the caller passes a valid receiver or null.
        match unsafe { $crate::ios::objc::verify(receiver, sel, $enc) } {
            Ok(()) => {
                $crate::ios::objc::trace(receiver, sel);
                // SAFETY: the runtime reported exactly this signature.
                let f: unsafe extern "C" fn(
                    *mut ::objc2::runtime::AnyObject,
                    ::objc2::runtime::Sel
                    $(, $ty)*
                ) -> $ret = unsafe { ::std::mem::transmute(::objc2::ffi::objc_msgSend as *const ()) };
                Ok(unsafe { f(receiver, sel $(, $arg)*) })
            }
            Err(error) => Err(error),
        }
    }};
}
pub(crate) use send;

/// With `SOCODE_SIM_HELPER_TRACE` set, logs every checked message before
/// it is sent (to find the call behind an Objective-C exception).
pub fn trace(receiver: *mut AnyObject, sel: Sel) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *ON.get_or_init(|| std::env::var_os("SOCODE_SIM_HELPER_TRACE").is_some()) {
        eprintln!("socode-sim-helper: send {}", describe(receiver, sel));
    }
}

/// A class by name, as a receiver for class methods.
pub fn class(name: &CStr) -> Result<*mut AnyObject, ApiError> {
    AnyClass::get(name)
        .map(|class| class as *const AnyClass as *mut AnyObject)
        .ok_or_else(|| ApiError::missing(name.to_string_lossy().into_owned()))
}

/// Retains a `+0` object result (`nil` stays `None`).
///
/// # Safety
/// `ptr` must be null or a valid object.
pub unsafe fn retain(ptr: *mut AnyObject) -> Option<Retained<AnyObject>> {
    // SAFETY: forwarded from the caller.
    unsafe { Retained::retain(ptr) }
}

/// An object as a receiver.
pub fn ptr(object: &AnyObject) -> *mut AnyObject {
    object as *const AnyObject as *mut AnyObject
}

/// `-[NSObject respondsToSelector:]`, which proxies forward.
pub fn responds(object: &AnyObject, sel: &CStr) -> bool {
    let sel = Sel::register(sel);
    // SAFETY: every object implements respondsToSelector: with this
    // signature.
    unsafe {
        let f: unsafe extern "C" fn(*mut AnyObject, Sel, Sel) -> Bool =
            std::mem::transmute(ffi::objc_msgSend as *const ());
        f(ptr(object), Sel::register(c"respondsToSelector:"), sel).as_bool()
    }
}

/// An NSString's text.
pub fn string(object: &AnyObject) -> Option<String> {
    let utf8: *const c_char = send!(
        ptr(object),
        c"UTF8String",
        "r*@:",
        fn() -> *const c_char,
        ()
    )
    .ok()?;
    if utf8.is_null() {
        return None;
    }
    // SAFETY: UTF8String answers a NUL-terminated string that lives as long
    // as the autorelease pool, and we copy it at once.
    Some(
        unsafe { CStr::from_ptr(utf8) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// A new NSString (+1).
pub fn ns_string(text: &str) -> Option<Retained<AnyObject>> {
    let class = class(c"NSString").ok()?;
    let cstring = std::ffi::CString::new(text).ok()?;
    let object: *mut AnyObject = send!(
        class,
        c"stringWithUTF8String:",
        "@@:r*",
        fn(*const c_char) -> *mut AnyObject,
        (cstring.as_ptr())
    )
    .ok()?;
    // SAFETY: a +0 autoreleased result.
    unsafe { retain(object) }
}

/// The class name of an object, for logs.
pub fn class_name(object: &AnyObject) -> String {
    // SAFETY: a valid object.
    unsafe {
        let class = ffi::object_getClass(ptr(object));
        if class.is_null() {
            return "?".into();
        }
        (*class).name().to_string_lossy().into_owned()
    }
}

/// `-[NSObject valueForKey:]` (KVC), the way serve-sim reads private
/// properties that have no plain getter on proxies.
pub fn value_for_key(
    object: &AnyObject,
    key: &str,
) -> Result<Option<Retained<AnyObject>>, ApiError> {
    let key_string = ns_string(key).ok_or_else(|| ApiError::missing("NSString"))?;
    let value: *mut AnyObject = send!(
        ptr(object),
        c"valueForKey:",
        "@@:@",
        fn(*mut AnyObject) -> *mut AnyObject,
        (ptr(&key_string))
    )?;
    // SAFETY: a +0 result.
    Ok(unsafe { retain(value) })
}

/// The elements of an NSArray.
pub fn array(object: &AnyObject) -> Result<Vec<Retained<AnyObject>>, ApiError> {
    let count: usize = send!(ptr(object), c"count", "Q@:", fn() -> usize, ())?;
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let item: *mut AnyObject = send!(
            ptr(object),
            c"objectAtIndex:",
            "@@:Q",
            fn(usize) -> *mut AnyObject,
            (index)
        )?;
        // SAFETY: a +0 result the array keeps alive.
        if let Some(item) = unsafe { retain(item) } {
            out.push(item);
        }
    }
    Ok(out)
}

/// The NSError an out-parameter call left, as text.
pub fn error_text(error: *mut AnyObject) -> String {
    if error.is_null() {
        return "unknown error".into();
    }
    // SAFETY: a valid NSError from an out-parameter.
    let description: Result<*mut AnyObject, _> = send!(
        error,
        c"localizedDescription",
        "@@:",
        fn() -> *mut AnyObject,
        ()
    );
    match description {
        // SAFETY: a valid NSString.
        Ok(text) if !text.is_null() => {
            string(unsafe { &*text }).unwrap_or_else(|| "unknown error".into())
        }
        _ => "unknown error".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_offsets_qualifiers_and_names() {
        assert_eq!(normalize_encoding("v24@0:8I16B20"), "v@:IB");
        assert_eq!(normalize_encoding("r*16@0:8"), "*@:");
        assert_eq!(normalize_encoding("@@:r*"), "@@:*");
        assert_eq!(normalize_encoding("@24@0:8r*16"), "@@:*");
        assert_eq!(
            normalize_encoding("@\"NSString\"16@0:8"),
            "@@:",
            "quoted class names are dropped"
        );
        assert_eq!(
            normalize_encoding("{CGSize=\"width\"d\"height\"d}16@0:8"),
            "{CGSize=dd}@:"
        );
        assert_eq!(normalize_encoding("v48@0:8@16@24@?32@?40"), "v@:@@@?@?");
    }

    #[test]
    fn splits_types() {
        assert_eq!(
            split_types("v@:@^@@?{CGSize=dd}^{Foo={Bar=ii}}"),
            vec![
                "v",
                "@",
                ":",
                "@",
                "^@",
                "@?",
                "{CGSize=dd}",
                "^{Foo={Bar=ii}}"
            ]
        );
    }

    #[test]
    fn matches_with_wildcards() {
        assert!(encoding_matches("@@:@^@", "@32@0:8@16^@24"));
        assert!(!encoding_matches("@@:@^@", "@24@0:8@16"));
        assert!(!encoding_matches("v@:@", "v24@0:8I16"));
        assert!(encoding_matches(
            "v@:^vB@@?",
            "v44@0:8^{IndigoMessage=I}16B24@28@?36"
        ));
        assert!(!encoding_matches("v@:^vB@@?", "v44@0:8Q16B24@28@?36"));
        assert!(
            encoding_matches("v@:[4C]", "v24@0:8[4C]16"),
            "digits inside types stay"
        );
        assert!(encoding_matches("{CGSize}@:", "{CGSize=dd}16@0:8"));
        assert!(!encoding_matches("{CGSize}@:", "{CGPoint=dd}16@0:8"));
        assert!(encoding_matches("Q@:", "Q16@0:8"));
    }

    #[test]
    fn verify_checks_real_methods() {
        let class = class(c"NSString").unwrap();
        let sel = Sel::register(c"stringWithUTF8String:");
        // SAFETY: a class object.
        unsafe {
            assert!(verify(class, sel, "@@:r*").is_ok());
            let wrong = verify(class, Sel::register(c"string"), "v@:").unwrap_err();
            assert!(wrong.detail.contains("signature changed"), "{wrong}");
            let missing = verify(class, Sel::register(c"socodeNoSuchMethod"), "v@:").unwrap_err();
            assert_eq!(missing.detail, "not found");
        }
        let text = ns_string("ş-text").unwrap();
        assert_eq!(string(&text).as_deref(), Some("ş-text"));
        assert!(!class_name(&text).is_empty());
    }
}
