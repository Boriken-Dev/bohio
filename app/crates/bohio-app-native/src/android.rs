//! What Rust code in the app needs of Android: the running Java machine and the app's context.

use std::sync::Once;

use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::JObject;
use jni::{Env, EnvUnowned};

static ONCE: Once = Once::new();

/// `MainActivity.start(context)`, called with the application's context before anything else of this file is used.
#[unsafe(no_mangle)]
pub extern "system" fn Java_dev_boriken_batey_MainActivity_start<'caller>(
    mut env: EnvUnowned<'caller>,
    _activity: JObject<'caller>,
    context: JObject<'caller>,
) {
    env.with_env(|env| start(env, &context))
        .resolve::<ThrowRuntimeExAndDefault>();
}

/// An activity is made more than once in one process: the first one counts.
fn start(env: &mut Env<'_>, context: &JObject<'_>) -> jni::errors::Result<()> {
    let mut done = Ok(());
    ONCE.call_once(|| done = give(env, context));
    done
}

fn give(env: &mut Env<'_>, context: &JObject<'_>) -> jni::errors::Result<()> {
    // Certificates are checked by Android's own verifier.
    let local = env.new_local_ref(context)?;
    rustls_platform_verifier::android::init_with_env(env, local)?;
    // Loudspeakers are asked for through it.
    let machine = env.get_java_vm()?.get_raw();
    let context = env.new_global_ref(context)?.into_raw();
    // SAFETY: both stay valid for as long as the process runs, the reference because nothing deletes it, and `ONCE` lets
    // this happen a single time.
    unsafe { ndk_context::initialize_android_context(machine.cast(), context.cast()) };
    Ok(())
}
