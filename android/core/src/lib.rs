//! Android's door to the phone core. Kotlin calls in through a few functions
//! and gets every event back as one JSON string.
use jni::{
    objects::{GlobalRef, JClass, JObject, JString, JValue},
    sys::{jint, jlong},
    JNIEnv, JavaVM,
};
use orbit_phone::Emit;
use std::{os::fd::FromRawFd, sync::Arc};

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

#[no_mangle]
pub extern "system" fn Java_ca_orbit_link_Native_start(mut env: JNIEnv, _: JClass, config: JString, sink: JObject) {
    let Ok(c) = serde_json::from_str::<orbit_phone::Config>(&text(&mut env, &config)) else {
        return;
    };
    let (Ok(vm), Ok(sink)) = (env.get_java_vm(), env.new_global_ref(sink)) else {
        return;
    };
    orbit_phone::start(c, emitter(vm, sink));
}

fn emitter(vm: JavaVM, sink: GlobalRef) -> Emit {
    Arc::new(move |v| {
        let Ok(mut env) = vm.attach_current_thread_as_daemon() else { return };
        // A frame per event, or local references would pile up on this thread.
        let _ = env.with_local_frame(8, |env| -> jni::errors::Result<()> {
            let s = env.new_string(v.to_string())?;
            let r = env.call_method(&sink, "event", "(Ljava/lang/String;)V", &[JValue::Object(&s)]);
            if r.is_err() {
                let _ = env.exception_clear();
            }
            Ok(())
        });
    })
}

#[no_mangle]
pub extern "system" fn Java_ca_orbit_link_Native_stop(_: JNIEnv, _: JClass) {
    orbit_phone::stop();
}

#[no_mangle]
pub extern "system" fn Java_ca_orbit_link_Native_wake(_: JNIEnv, _: JClass) {
    orbit_phone::wake();
}

#[no_mangle]
pub extern "system" fn Java_ca_orbit_link_Native_send(mut env: JNIEnv, _: JClass, msg: JString) {
    orbit_phone::send(&text(&mut env, &msg));
}

/// Takes ownership of `fd`. Files queue up until the PC is reachable.
#[no_mangle]
pub extern "system" fn Java_ca_orbit_link_Native_sendFile(mut env: JNIEnv, _: JClass, fd: jint, name: JString, size: jlong) {
    let f = unsafe { std::fs::File::from_raw_fd(fd) };
    let name = text(&mut env, &name);
    orbit_phone::send_file(f, name, size.max(0) as u64);
}
