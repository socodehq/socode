//! The C, CoreFoundation and Objective-C runtime calls the guest programs
//! make. No crate dependencies: every private symbol is looked up with
//! `dlsym` and checked before it is called.

#![allow(non_upper_case_globals, clippy::missing_safety_doc)]

use std::ffi::{c_char, c_void, CString};

pub type Id = *mut c_void;
pub type Sel = *mut c_void;
pub type Class = *mut c_void;
pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;

pub const RTLD_NOW: i32 = 2;

extern "C" {
    pub fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    pub fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    pub fn notify_post(name: *const c_char) -> u32;
    pub fn mach_absolute_time() -> u64;
    pub fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    pub static kCFPreferencesCurrentUser: CFStringRef;
    pub static kCFPreferencesAnyHost: CFStringRef;
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFGetTypeID(cf: CFTypeRef) -> usize;
    pub fn CFNumberGetTypeID() -> usize;
    pub fn CFNumberCreate(alloc: *const c_void, kind: isize, value: *const c_void) -> CFTypeRef;
    pub fn CFNumberGetValue(number: CFTypeRef, kind: isize, value: *mut c_void) -> u8;
    pub fn CFStringCreateWithCString(
        alloc: *const c_void,
        text: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    pub fn CFPreferencesCopyValue(
        key: CFStringRef,
        app: CFStringRef,
        user: CFStringRef,
        host: CFStringRef,
    ) -> CFTypeRef;
    pub fn CFPreferencesSetValue(
        key: CFStringRef,
        value: CFTypeRef,
        app: CFStringRef,
        user: CFStringRef,
        host: CFStringRef,
    );
    pub fn CFPreferencesSynchronize(app: CFStringRef, user: CFStringRef, host: CFStringRef) -> u8;
}

/// `kCFNumberIntType`.
pub const kCFNumberIntType: isize = 9;
/// `kCFStringEncodingUTF8`.
pub const kCFStringEncodingUTF8: u32 = 0x0800_0100;

#[link(name = "objc")]
extern "C" {
    pub fn objc_getClass(name: *const c_char) -> Class;
    pub fn sel_registerName(name: *const c_char) -> Sel;
    pub fn objc_allocateClassPair(superclass: Class, name: *const c_char, extra: usize) -> Class;
    pub fn objc_registerClassPair(cls: Class);
    pub fn class_addMethod(cls: Class, sel: Sel, imp: *const c_void, types: *const c_char) -> u8;
    pub fn objc_setAssociatedObject(object: Id, key: *const c_void, value: Id, policy: usize);
    pub fn objc_getAssociatedObject(object: Id, key: *const c_void) -> Id;
    pub fn objc_autoreleasePoolPush() -> *mut c_void;
    pub fn objc_autoreleasePoolPop(pool: *mut c_void);
    pub fn objc_msgSend();
}

/// `OBJC_ASSOCIATION_RETAIN_NONATOMIC`.
pub const OBJC_ASSOCIATION_RETAIN_NONATOMIC: usize = 1;

// Foundation must be loaded for NSString, NSNumber and friends.
#[link(name = "Foundation", kind = "framework")]
extern "C" {}

/// A NUL-terminated copy of `text` (no interior NULs in our literals).
pub fn cstr(text: &str) -> CString {
    CString::new(text).expect("no NUL in a literal")
}

/// `dlopen(path, RTLD_NOW)`, null when it fails.
pub fn open(path: &str) -> *mut c_void {
    let path = cstr(path);
    // SAFETY: a valid C string.
    unsafe { dlopen(path.as_ptr(), RTLD_NOW) }
}

/// `dlsym`, null when the handle or symbol is missing.
///
/// # Safety
/// `handle` must be null or a handle `dlopen` returned.
pub unsafe fn symbol(handle: *mut c_void, name: &str) -> *mut c_void {
    if handle.is_null() {
        return std::ptr::null_mut();
    }
    let name = cstr(name);
    // SAFETY: a valid handle (the caller's promise) and C string.
    unsafe { dlsym(handle, name.as_ptr()) }
}

/// A CFString the caller releases.
pub fn cf_string(text: &str) -> CFStringRef {
    let text = cstr(text);
    // SAFETY: a valid C string.
    unsafe { CFStringCreateWithCString(std::ptr::null(), text.as_ptr(), kCFStringEncodingUTF8) }
}

pub fn class(name: &str) -> Class {
    let name = cstr(name);
    // SAFETY: a valid C string.
    unsafe { objc_getClass(name.as_ptr()) }
}

pub fn sel(name: &str) -> Sel {
    let name = cstr(name);
    // SAFETY: a valid C string.
    unsafe { sel_registerName(name.as_ptr()) }
}

/// `objc_msgSend` typed for one call shape.
///
/// # Safety
/// `F` must be an `extern "C"` function pointer type matching the method's
/// real signature (receiver, selector, arguments).
pub unsafe fn msg<F: Copy>() -> F {
    assert_eq!(
        std::mem::size_of::<F>(),
        std::mem::size_of::<*const c_void>()
    );
    let f = objc_msgSend as *const c_void;
    std::mem::transmute_copy(&f)
}

/// `[NSString stringWithUTF8String:]` (autoreleased).
pub fn ns_string(text: &str) -> Id {
    let text = cstr(text);
    // SAFETY: NSString's class method takes a C string and answers an id.
    unsafe {
        let f: extern "C" fn(Class, Sel, *const c_char) -> Id = msg();
        f(
            class("NSString"),
            sel("stringWithUTF8String:"),
            text.as_ptr(),
        )
    }
}

/// `[NSNumber numberWithUnsignedInt:]` (autoreleased).
pub fn ns_u32(value: u32) -> Id {
    // SAFETY: NSNumber's class method takes an unsigned int.
    unsafe {
        let f: extern "C" fn(Class, Sel, u32) -> Id = msg();
        f(class("NSNumber"), sel("numberWithUnsignedInt:"), value)
    }
}

/// `[NSNumber numberWithBool:]` (autoreleased).
pub fn ns_bool(value: bool) -> Id {
    // SAFETY: NSNumber's class method takes a BOOL (bool on arm64).
    unsafe {
        let f: extern "C" fn(Class, Sel, bool) -> Id = msg();
        f(class("NSNumber"), sel("numberWithBool:"), value)
    }
}

/// `[NSDictionary dictionaryWithObjects:forKeys:count:]` (autoreleased).
pub fn ns_dictionary(pairs: &[(&str, Id)]) -> Id {
    let keys: Vec<Id> = pairs.iter().map(|(k, _)| ns_string(k)).collect();
    let values: Vec<Id> = pairs.iter().map(|(_, v)| *v).collect();
    // SAFETY: two arrays of `count` objects.
    unsafe {
        let f: extern "C" fn(Class, Sel, *const Id, *const Id, usize) -> Id = msg();
        f(
            class("NSDictionary"),
            sel("dictionaryWithObjects:forKeys:count:"),
            values.as_ptr(),
            keys.as_ptr(),
            keys.len(),
        )
    }
}

/// `[NSArray arrayWithObjects:count:]` (autoreleased).
pub fn ns_array(items: &[Id]) -> Id {
    // SAFETY: an array of `count` objects.
    unsafe {
        let f: extern "C" fn(Class, Sel, *const Id, usize) -> Id = msg();
        f(
            class("NSArray"),
            sel("arrayWithObjects:count:"),
            items.as_ptr(),
            items.len(),
        )
    }
}

/// A symbol `dlsym` found, as a typed function pointer.
///
/// # Safety
/// `F` must be an `extern "C"` function pointer type matching the symbol's
/// real signature, and `ptr` a non-null function address.
pub unsafe fn function<F: Copy>(ptr: *mut c_void) -> F {
    assert_eq!(std::mem::size_of::<F>(), std::mem::size_of::<*mut c_void>());
    assert!(!ptr.is_null());
    std::mem::transmute_copy(&ptr)
}
