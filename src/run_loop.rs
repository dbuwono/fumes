use std::sync::Mutex;

use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, define_class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::AnyObject,
    sel,
};
use objc2_app_kit::NSEventTrackingRunLoopMode;
use objc2_foundation::{NSArray, NSObject, NSRunLoopCommonModes};

type MainThreadAction = Mutex<Option<Box<dyn FnOnce() + Send>>>;

define_class!(
    // SAFETY: NSObject has no subclassing requirements.
    #[unsafe(super = NSObject)]
    #[ivars = MainThreadAction]
    struct RunLoopAction;

    impl RunLoopAction {
        #[unsafe(method(invoke:))]
        fn invoke(&self, _argument: Option<&AnyObject>) {
            let _main = MainThreadMarker::new().expect("main thread");
            let action = self.ivars().lock().expect("run loop action").take();
            if let Some(action) = action {
                action();
            }
        }
    }
);

pub fn on_main(action: impl FnOnce() + Send + 'static) {
    autoreleasepool(|_| {
        let task = RunLoopAction::alloc().set_ivars(Mutex::new(Some(Box::new(action))));
        // SAFETY: NSObject implements init and retains the receiver of a queued selector.
        // The selector takes one nullable object argument and runs on the main thread.
        unsafe {
            let task: Retained<RunLoopAction> = msg_send![super(task), init];
            let modes = NSArray::from_slice(&[NSRunLoopCommonModes, NSEventTrackingRunLoopMode]);
            // AppKit controls can use an event tracking mode and can defer the main dispatch queue.
            let _: () = msg_send![
                &*task,
                performSelectorOnMainThread: sel!(invoke:),
                withObject: None::<&AnyObject>,
                waitUntilDone: false,
                modes: &*modes
            ];
        }
    });
}
