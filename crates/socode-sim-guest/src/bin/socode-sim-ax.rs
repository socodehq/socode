//! `socode-sim-ax`: reads and writes the simulator-wide accessibility
//! settings `simctl ui` does not cover (L6). Runs inside the simulator via
//! `xcrun simctl spawn <udid> socode-sim-ax …`.
//!
//! Ported from serve-sim 0.1.47 `Sources/SimAXSettings/sim-ax-settings.m`
//! (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
//! licensed under Apache-2.0. Modified for SOCode: rewritten in Rust; the
//! protocol lives in `socode_sim_guest::ax`.
//!
//! It calls the same private libAccessibility and MediaAccessibility setters
//! the Xcode Devices app uses: they write the preference and post the
//! Darwin notification that makes running apps pick the change up live.

#[cfg(target_vendor = "apple")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match socode_sim_guest::ax::parse_args(&args) {
        Ok(command) => guest::run(command),
        Err(usage) => {
            eprintln!("{}", usage.message);
            usage.code
        }
    };
    std::process::exit(code);
}

#[cfg(not(target_vendor = "apple"))]
fn main() {
    eprintln!("socode-sim-ax runs only inside an iOS Simulator");
    std::process::exit(2);
}

#[cfg(target_vendor = "apple")]
mod guest {
    use socode_sim_guest::ax::{
        status_json, ColorFilter, Command, Key, Value, GLASS_DOMAIN, GLASS_KEY, GLASS_NOTIFICATION,
        KEYS, MA_COLOR_CATEGORY,
    };
    use socode_sim_guest::ffi::*;
    use std::ffi::c_void;

    const AX_PATH: &str = "/usr/lib/libAccessibility.dylib";
    const MA_PATH: &str =
        "/System/Library/Frameworks/MediaAccessibility.framework/MediaAccessibility";

    /// A missing library or symbol ends the program with code 2.
    struct Missing(String);

    fn require(path: &str, name: &str) -> Result<*mut c_void, Missing> {
        // SAFETY: the handle comes straight from dlopen.
        let sym = unsafe { symbol(open(path), name) };
        if sym.is_null() {
            Err(Missing(name.to_string()))
        } else {
            Ok(sym)
        }
    }

    fn get_bool(getter: &str) -> Result<bool, Missing> {
        let f = require(AX_PATH, getter)?;
        // SAFETY: `_AXS…Enabled` takes nothing and answers a C int/Boolean.
        let f: extern "C" fn() -> i32 = unsafe { function(f) };
        Ok(f() & 0xff != 0)
    }

    fn set_bool(setter: &str, on: bool) -> Result<(), Missing> {
        let f = require(AX_PATH, setter)?;
        // SAFETY: `_AXSSet…Enabled` takes one C int/Boolean.
        let f: extern "C" fn(i32) = unsafe { function(f) };
        f(i32::from(on));
        Ok(())
    }

    fn color_filter() -> Result<ColorFilter, Missing> {
        let get_type = require(MA_PATH, "MADisplayFilterPrefGetType")?;
        let get_enabled = require(MA_PATH, "MADisplayFilterPrefGetCategoryEnabled")?;
        // SAFETY: MediaAccessibility's (long) -> long and (long) -> int getters.
        let (get_type, get_enabled): (extern "C" fn(i64) -> i64, extern "C" fn(i64) -> i32) =
            unsafe { (function(get_type), function(get_enabled)) };
        Ok(ColorFilter::from_ma(
            get_type(MA_COLOR_CATEGORY),
            get_enabled(MA_COLOR_CATEGORY) & 0xff != 0,
        ))
    }

    fn set_color_filter(filter: ColorFilter) -> Result<(), Missing> {
        let set_type = require(MA_PATH, "MADisplayFilterPrefSetType")?;
        let set_enabled = require(MA_PATH, "MADisplayFilterPrefSetCategoryEnabled")?;
        // SAFETY: MediaAccessibility's (long, long) and (long, int) setters.
        let (set_type, set_enabled): (extern "C" fn(i64, i64), extern "C" fn(i64, i32)) =
            unsafe { (function(set_type), function(set_enabled)) };
        if filter == ColorFilter::None {
            set_enabled(MA_COLOR_CATEGORY, 0);
        } else {
            set_type(MA_COLOR_CATEGORY, filter.ma_type());
            set_enabled(MA_COLOR_CATEGORY, 1);
        }
        // Keep com.apple.Accessibility's grayscale flag in step, as the Xcode
        // Devices app does for the Grayscale filter.
        set_bool("_AXSGrayscaleSetEnabled", filter == ColorFilter::Grayscale)
    }

    fn liquid_glass_tinted() -> bool {
        let key = cf_string(GLASS_KEY);
        let domain = cf_string(GLASS_DOMAIN);
        let mut tinted = false;
        // SAFETY: CoreFoundation calls on objects created above; the copied
        // value is released.
        unsafe {
            let value = CFPreferencesCopyValue(
                key,
                domain,
                kCFPreferencesCurrentUser,
                kCFPreferencesAnyHost,
            );
            if !value.is_null() {
                if CFGetTypeID(value) == CFNumberGetTypeID() {
                    let mut n: i32 = 0;
                    CFNumberGetValue(value, kCFNumberIntType, (&mut n as *mut i32).cast());
                    tinted = n == 1;
                }
                CFRelease(value);
            }
            CFRelease(key);
            CFRelease(domain);
        }
        tinted
    }

    fn set_liquid_glass(tinted: bool) {
        let key = cf_string(GLASS_KEY);
        let domain = cf_string(GLASS_DOMAIN);
        let n: i32 = i32::from(tinted);
        let notification = cstr(GLASS_NOTIFICATION);
        // SAFETY: CoreFoundation calls on objects created here, all released.
        unsafe {
            let value = CFNumberCreate(
                std::ptr::null(),
                kCFNumberIntType,
                (&n as *const i32).cast(),
            );
            CFPreferencesSetValue(
                key,
                value,
                domain,
                kCFPreferencesCurrentUser,
                kCFPreferencesAnyHost,
            );
            CFPreferencesSynchronize(domain, kCFPreferencesCurrentUser, kCFPreferencesAnyHost);
            CFRelease(value);
            CFRelease(key);
            CFRelease(domain);
            notify_post(notification.as_ptr());
        }
    }

    fn get(key: Key) -> Result<&'static str, Missing> {
        Ok(match key {
            Key::ColorFilter => color_filter()?.name(),
            Key::Grayscale => {
                socode_sim_guest::ax::switch_name(color_filter()? == ColorFilter::Grayscale)
            }
            Key::LiquidGlass => {
                if liquid_glass_tinted() {
                    "tinted"
                } else {
                    "clear"
                }
            }
            _ => {
                let symbols = key.bool_symbols().expect("a switch with symbols");
                socode_sim_guest::ax::switch_name(get_bool(symbols.getter)?)
            }
        })
    }

    fn set(key: Key, value: Value) -> Result<(), Missing> {
        match (key, value) {
            (Key::ColorFilter, Value::Filter(filter)) => set_color_filter(filter),
            (Key::Grayscale, Value::Switch(on)) => {
                if on {
                    set_color_filter(ColorFilter::Grayscale)
                } else if color_filter()? == ColorFilter::Grayscale {
                    set_color_filter(ColorFilter::None)
                } else {
                    Ok(())
                }
            }
            (Key::LiquidGlass, Value::Glass(tinted)) => {
                set_liquid_glass(tinted);
                Ok(())
            }
            (_, Value::Switch(on)) => {
                let symbols = key.bool_symbols().expect("a switch with symbols");
                set_bool(symbols.setter, on)
            }
            _ => unreachable!("parse_value checks the value against its key"),
        }
    }

    pub fn run(command: Command) -> i32 {
        let status = || {
            KEYS.iter()
                .map(|k| get(*k).map(|v| (*k, v)))
                .collect::<Result<Vec<_>, _>>()
                .map(|values| println!("{}", status_json(&values)))
        };
        let result = match command {
            Command::Status => status(),
            Command::Get(key) => get(key).map(|v| println!("{v}")),
            // Answers the new state, saving the host a second spawn.
            Command::Set(key, value) => set(key, value).and_then(|()| status()),
        };
        match result {
            Ok(()) => 0,
            Err(Missing(name)) => {
                eprintln!("socode-sim-ax: missing symbol {name}");
                2
            }
        }
    }
}
