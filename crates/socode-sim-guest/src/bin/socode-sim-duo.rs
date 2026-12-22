//! `socode-sim-duo`: the guest HID service for iPhone Duo's hinge, its
//! physical orientation and hardware buttons (L5). Runs inside the simulator
//! via `xcrun simctl spawn <udid> socode-sim-duo` and reads one command per
//! line on stdin (`socode_sim_guest::duo`), answering `OK` or `ERROR`.
//!
//! Ported from serve-sim 0.1.47 `Sources/SimDuoHID/main.m`
//! (https://github.com/EvanBacon/serve-sim), Copyright 2026 Evan Bacon,
//! licensed under Apache-2.0. Modified for SOCode: rewritten in Rust over
//! the Objective-C runtime, the protocol split into `socode_sim_guest::duo`.

#[cfg(target_vendor = "apple")]
fn main() {
    std::process::exit(guest::run());
}

#[cfg(not(target_vendor = "apple"))]
fn main() {
    eprintln!("socode-sim-duo runs only inside an iOS Simulator");
    std::process::exit(2);
}

#[cfg(target_vendor = "apple")]
mod guest {
    use socode_sim_guest::duo::{
        hinge_payload, orientation_payload, parse_line, sweep_angles, sweep_step_micros, Command,
        BUTTONS_PAGE, BUTTONS_USAGE, HINGE_PAGE, HINGE_USAGE,
    };
    use socode_sim_guest::ffi::*;
    use std::ffi::c_void;
    use std::io::{BufRead, Write};

    type VendorFn =
        extern "C" fn(*const c_void, u64, u32, u32, u32, *const u8, isize, u32) -> CFTypeRef;
    type KeyboardFn = extern "C" fn(*const c_void, u64, u32, u32, u8, u32) -> CFTypeRef;

    /// The key under which each delegate keeps its properties dictionary.
    static PROPERTIES_KEY: u8 = 0;

    extern "C" fn property_for_key(this: Id, _: Sel, key: Id, _service: Id) -> Id {
        // SAFETY: `this` is our delegate; its associated object is an
        // NSDictionary (or nil, and messaging nil answers nil).
        unsafe {
            let dict = objc_getAssociatedObject(this, (&PROPERTIES_KEY as *const u8).cast());
            let f: extern "C" fn(Id, Sel, Id) -> Id = msg();
            f(dict, sel("objectForKey:"), key)
        }
    }
    extern "C" fn set_property(_: Id, _: Sel, _: Id, _: Id, _: Id) -> bool {
        true
    }
    extern "C" fn copy_event(_: Id, _: Sel, _: Id, _: Id) -> Id {
        std::ptr::null_mut()
    }
    extern "C" fn set_output_event(_: Id, _: Sel, _: Id, _: Id) -> bool {
        true
    }
    extern "C" fn notification(_: Id, _: Sel, _: u32, _: Id, _: Id) {}

    /// The delegate class HIDVirtualEventService asks for its properties.
    fn delegate_class() -> Class {
        let name = cstr("SOCodeDuoServiceDelegate");
        // SAFETY: registers a new NSObject subclass once, with methods whose
        // type encodings match the functions above.
        unsafe {
            let existing = objc_getClass(name.as_ptr());
            if !existing.is_null() {
                return existing;
            }
            let cls = objc_allocateClassPair(class("NSObject"), name.as_ptr(), 0);
            let add = |selector: &str, imp: *const c_void, types: &str| {
                let types = cstr(types);
                class_addMethod(cls, sel(selector), imp, types.as_ptr());
            };
            add(
                "propertyForKey:forService:",
                property_for_key as *const c_void,
                "@@:@@",
            );
            add(
                "setProperty:forKey:forService:",
                set_property as *const c_void,
                "B@:@@@",
            );
            add(
                "copyEventMatching:forService:",
                copy_event as *const c_void,
                "@@:@@",
            );
            add(
                "setOutputEvent:forService:",
                set_output_event as *const c_void,
                "B@:@@",
            );
            add(
                "notification:withProperty:forService:",
                notification as *const c_void,
                "v@:I@@",
            );
            objc_registerClassPair(cls);
            cls
        }
    }

    /// A virtual HID service for `page`/`usage`, or null when the private
    /// class is missing or does not activate.
    fn service(page: u32, usage: u32, built_in: bool) -> Id {
        let service_class = class("HIDVirtualEventService");
        if service_class.is_null() {
            return std::ptr::null_mut();
        }
        let pairs = ns_dictionary(&[
            ("DeviceUsagePage", ns_u32(page)),
            ("DeviceUsage", ns_u32(usage)),
        ]);
        let properties = ns_dictionary(&[
            ("PrimaryUsagePage", ns_u32(page)),
            ("PrimaryUsage", ns_u32(usage)),
            ("DeviceUsagePairs", ns_array(&[pairs])),
            ("Transport", ns_string("CoreDevice")),
            ("Product", ns_string("SOCode Duo HID")),
            ("Built-In", ns_bool(built_in)),
            ("VendorID", ns_u32(0)),
            ("ProductID", ns_u32(0)),
            ("VersionNumber", ns_u32(0)),
            ("ReportInterval", ns_u32(8000)),
        ]);
        // SAFETY: alloc/init, setDelegate:, setDispatchQueue:, activate and
        // serviceID with the signatures serve-sim calls them with; objects
        // stay alive for the life of the program (never released).
        unsafe {
            let new: extern "C" fn(Class, Sel) -> Id = msg();
            let instance = new(service_class, sel("new"));
            let delegate = new(delegate_class(), sel("new"));
            if instance.is_null() || delegate.is_null() {
                return std::ptr::null_mut();
            }
            objc_setAssociatedObject(
                delegate,
                (&PROPERTIES_KEY as *const u8).cast(),
                properties,
                OBJC_ASSOCIATION_RETAIN_NONATOMIC,
            );
            let set: extern "C" fn(Id, Sel, Id) = msg();
            set(instance, sel("setDelegate:"), delegate);
            let label = cstr("dev.socode.sim-duo");
            let queue = dispatch_queue_create(label.as_ptr(), std::ptr::null());
            set(instance, sel("setDispatchQueue:"), queue.cast());
            let call: extern "C" fn(Id, Sel) = msg();
            call(instance, sel("activate"));
            let id: extern "C" fn(Id, Sel) -> u64 = msg();
            if id(instance, sel("serviceID")) == 0 {
                return std::ptr::null_mut();
            }
            instance
        }
    }

    fn send(service: Id, event: CFTypeRef) -> bool {
        if event.is_null() {
            return false;
        }
        // SAFETY: `dispatchEvent:` takes the IOHIDEvent (a CF object, also
        // an Objective-C object) and answers a BOOL; the event is ours to
        // release.
        unsafe {
            let f: extern "C" fn(Id, Sel, CFTypeRef) -> bool = msg();
            let ok = f(service, sel("dispatchEvent:"), event);
            CFRelease(event);
            ok
        }
    }

    pub fn run() -> i32 {
        open("/System/Library/PrivateFrameworks/HID.framework/HID");
        let io = open("/System/Library/Frameworks/IOKit.framework/IOKit");
        // SAFETY: the handle comes straight from dlopen.
        let (vendor, keyboard) = unsafe {
            (
                symbol(io, "IOHIDEventCreateVendorDefinedEvent"),
                symbol(io, "IOHIDEventCreateKeyboardEvent"),
            )
        };
        // SAFETY: the pool lives until the end of `run`.
        let pool = unsafe { objc_autoreleasePoolPush() };
        let hinge = service(HINGE_PAGE, HINGE_USAGE, false);
        let buttons = service(BUTTONS_PAGE, BUTTONS_USAGE, true);
        if vendor.is_null() || keyboard.is_null() || hinge.is_null() || buttons.is_null() {
            eprintln!("Duo HID service unavailable");
            return 1;
        }
        // SAFETY: IOKit's documented C signatures for these two creators.
        let (vendor, keyboard): (VendorFn, KeyboardFn) =
            unsafe { (function(vendor), function(keyboard)) };
        let vendor_event = |payload: &[u8]| {
            // SAFETY: the payload outlives the call, which copies it.
            let now = unsafe { mach_absolute_time() };
            vendor(
                std::ptr::null(),
                now,
                HINGE_PAGE,
                HINGE_USAGE,
                0,
                payload.as_ptr(),
                payload.len() as isize,
                0,
            )
        };
        // Let backboardd enumerate the new services.
        std::thread::sleep(std::time::Duration::from_millis(300));

        let stdin = std::io::stdin();
        let mut stdout = std::io::stdout();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            // SAFETY: a pool per command, popped below.
            let inner = unsafe { objc_autoreleasePoolPush() };
            let ok = match parse_line(&line) {
                Some(Command::Angle(degrees)) => send(hinge, vendor_event(&hinge_payload(degrees))),
                Some(Command::Sweep { from, to, millis }) => {
                    let pause = std::time::Duration::from_micros(sweep_step_micros(millis));
                    let angles = sweep_angles(from, to, millis);
                    let last = angles.len() - 1;
                    angles.iter().enumerate().all(|(i, degrees)| {
                        let ok = send(hinge, vendor_event(&hinge_payload(*degrees)));
                        if ok && i < last {
                            std::thread::sleep(pause);
                        }
                        ok
                    })
                }
                Some(Command::Orientation(o)) => match orientation_payload(o) {
                    Some(payload) => send(hinge, vendor_event(&payload)),
                    None => false,
                },
                Some(Command::Key { page, usage, down }) => {
                    // SAFETY: plain C call.
                    let now = unsafe { mach_absolute_time() };
                    send(
                        buttons,
                        keyboard(std::ptr::null(), now, page, usage, u8::from(down), 0),
                    )
                }
                None => false,
            };
            // SAFETY: pops the pool pushed above.
            unsafe { objc_autoreleasePoolPop(inner) };
            let _ = writeln!(stdout, "{}", if ok { "OK" } else { "ERROR" });
            let _ = stdout.flush();
        }
        // SAFETY: `cancel` takes nothing; the pool pushed at the start.
        unsafe {
            let cancel: extern "C" fn(Id, Sel) = msg();
            cancel(hinge, sel("cancel"));
            cancel(buttons, sel("cancel"));
            objc_autoreleasePoolPop(pool);
        }
        0
    }
}
