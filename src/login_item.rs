use objc2::{
    msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject},
};
use objc2_foundation::NSError;

// SMAppService is looked up by name at run time, so nothing else pulls the framework in.
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

const ENABLED: isize = 1;

fn service() -> Option<Retained<AnyObject>> {
    let class = AnyClass::get(c"SMAppService")?;
    // SAFETY: +[SMAppService mainAppService] takes no arguments and returns an object.
    unsafe { msg_send![class, mainAppService] }
}

pub fn is_enabled() -> bool {
    service().is_some_and(|service| {
        // SAFETY: -[SMAppService status] returns an NSInteger enumeration.
        let status: isize = unsafe { msg_send![&*service, status] };
        status == ENABLED
    })
}

pub fn set_enabled(enabled: bool) -> bool {
    let Some(service) = service() else {
        return false;
    };
    // SAFETY: Both methods take an NSError out-parameter and return a BOOL.
    let result: Result<(), Retained<NSError>> = unsafe {
        if enabled {
            msg_send![&*service, registerAndReturnError: _]
        } else {
            msg_send![&*service, unregisterAndReturnError: _]
        }
    };
    result.is_ok()
}
