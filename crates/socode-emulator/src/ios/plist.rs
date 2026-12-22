//! Property lists (Xcode's `version.plist`, a device type's
//! `capabilities.plist`) read with Foundation into JSON values.

use super::objc::{self, send};
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::{AnyObject, Bool};
use serde_json::{Map, Number, Value};
use std::ffi::{c_char, CStr};
use std::path::Path;

fn is_kind(object: &AnyObject, class: &CStr) -> bool {
    let Ok(class) = objc::class(class) else {
        return false;
    };
    send!(
        objc::ptr(object),
        c"isKindOfClass:",
        "B@:#",
        fn(*mut AnyObject) -> Bool,
        (class)
    )
    .map(Bool::as_bool)
    .unwrap_or(false)
}

fn to_value(object: &AnyObject, depth: usize) -> Value {
    if depth > 32 {
        return Value::Null;
    }
    if is_kind(object, c"NSString") {
        return objc::string(object)
            .map(Value::String)
            .unwrap_or(Value::Null);
    }
    if is_kind(object, c"NSNumber") {
        if objc::class_name(object).contains("Boolean") {
            let flag = send!(objc::ptr(object), c"boolValue", "B@:", fn() -> Bool, ())
                .map(Bool::as_bool)
                .unwrap_or(false);
            return Value::Bool(flag);
        }
        let kind: *const c_char = send!(
            objc::ptr(object),
            c"objCType",
            "r*@:",
            fn() -> *const c_char,
            ()
        )
        .unwrap_or(std::ptr::null());
        // SAFETY: objCType answers a NUL-terminated string or null.
        let kind = (!kind.is_null()).then(|| unsafe { CStr::from_ptr(kind) }.to_bytes().to_vec());
        if matches!(kind.as_deref(), Some(b"f") | Some(b"d")) {
            let float =
                send!(objc::ptr(object), c"doubleValue", "d@:", fn() -> f64, ()).unwrap_or(0.0);
            return Number::from_f64(float)
                .map(Value::Number)
                .unwrap_or(Value::Null);
        }
        let int = send!(objc::ptr(object), c"longLongValue", "q@:", fn() -> i64, ()).unwrap_or(0);
        return Value::Number(int.into());
    }
    if is_kind(object, c"NSArray") {
        return Value::Array(
            objc::array(object)
                .unwrap_or_default()
                .iter()
                .map(|item| to_value(item, depth + 1))
                .collect(),
        );
    }
    if is_kind(object, c"NSDictionary") {
        let mut map = Map::new();
        let keys: Result<*mut AnyObject, _> = send!(
            objc::ptr(object),
            c"allKeys",
            "@@:",
            fn() -> *mut AnyObject,
            ()
        );
        let Ok(keys) = keys else {
            return Value::Object(map);
        };
        if keys.is_null() {
            return Value::Object(map);
        }
        // SAFETY: a valid NSArray.
        for key in objc::array(unsafe { &*keys }).unwrap_or_default() {
            let Some(name) = objc::string(&key) else {
                continue;
            };
            let value: Result<*mut AnyObject, _> = send!(
                objc::ptr(object),
                c"objectForKey:",
                "@@:@",
                fn(*mut AnyObject) -> *mut AnyObject,
                (objc::ptr(&key))
            );
            if let Ok(value) = value {
                if !value.is_null() {
                    // SAFETY: a valid object the dictionary keeps alive.
                    map.insert(name, to_value(unsafe { &*value }, depth + 1));
                }
            }
        }
        return Value::Object(map);
    }
    Value::Null
}

/// Reads an XML or binary property list; `None` when it cannot be read.
pub fn read(path: &Path) -> Option<Value> {
    parse(&std::fs::read(path).ok()?)
}

/// Parses an XML, binary or OpenStep (`simctl listapps`) property list;
/// `None` when it is none of them.
pub fn parse(bytes: &[u8]) -> Option<Value> {
    autoreleasepool(|_| {
        let data: *mut AnyObject = send!(
            objc::class(c"NSData").ok()?,
            c"dataWithBytes:length:",
            "@@:r^vQ",
            fn(*const std::ffi::c_void, usize) -> *mut AnyObject,
            (bytes.as_ptr().cast(), bytes.len())
        )
        .ok()?;
        if data.is_null() {
            return None;
        }
        let mut error: *mut AnyObject = std::ptr::null_mut();
        let plist: *mut AnyObject = send!(
            objc::class(c"NSPropertyListSerialization").ok()?,
            c"propertyListWithData:options:format:error:",
            "@@:@Q^Q^@",
            fn(*mut AnyObject, usize, *mut usize, *mut *mut AnyObject) -> *mut AnyObject,
            (data, 0, std::ptr::null_mut(), &mut error)
        )
        .ok()?;
        // SAFETY: a +0 result or null.
        let plist: Retained<AnyObject> = unsafe { objc::retain(plist) }?;
        Some(to_value(&plist, 0))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_xml_plists() {
        let dir = std::env::temp_dir().join(format!("socode-plist-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("version.plist");
        std::fs::write(
            &path,
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleShortVersionString</key><string>27.2</string>
<key>displays</key><array><dict>
<key>hasDigitizer</key><true/><key>width</key><integer>1206</integer><key>scale</key><real>3.5</real>
</dict></array>
</dict></plist>"#,
        )
        .unwrap();
        let value = read(&path).unwrap();
        assert_eq!(value["CFBundleShortVersionString"], "27.2");
        assert_eq!(value["displays"][0]["hasDigitizer"], true);
        assert_eq!(value["displays"][0]["width"], 1206);
        assert_eq!(value["displays"][0]["scale"], 3.5);
        assert!(read(&dir.join("missing.plist")).is_none());
        // `simctl listapps` prints the OpenStep format.
        let apps = parse(
            br#"{ "com.example.app" = { ApplicationType = User; CFBundleDisplayName = Example; CFBundleShortVersionString = "1.2"; }; }"#,
        )
        .unwrap();
        assert_eq!(apps["com.example.app"]["ApplicationType"], "User");
        assert_eq!(apps["com.example.app"]["CFBundleShortVersionString"], "1.2");
        assert!(parse(b"{ not a plist").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
