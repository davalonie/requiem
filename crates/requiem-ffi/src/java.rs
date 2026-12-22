//! `com.requiem.app.core.NativeCore`. Each error arrives in Kotlin as a RuntimeException with its message, and a
//! panic too: neither crosses into the virtual machine.

use jni::EnvUnowned;
use jni::errors::ThrowRuntimeExAndDefault;
use jni::objects::{JObject, JString};
use jni::sys::{jboolean, jint, jlong};

/// JNI's own failures and Core's.
#[derive(Debug)]
struct Failure(String);

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Failure {}

impl From<jni::errors::Error> for Failure {
    fn from(e: jni::errors::Error) -> Self {
        Self(e.to_string())
    }
}

impl From<crate::Error> for Failure {
    fn from(e: crate::Error) -> Self {
        Self(e.to_string())
    }
}

/// A function that takes numbers and texts, by its JNI name.
macro_rules! export {
    ($name:ident($($arg:ident: $kind:ident),*) -> $answer:ident = $run:expr) => {
        // `env` is not used by a function that neither takes nor answers a text.
        #[allow(unsafe_code, unused_variables)]
        #[unsafe(no_mangle)]
        pub extern "system" fn $name<'caller>(
            mut env: EnvUnowned<'caller>,
            _this: JObject<'caller>,
            $($arg: export!(@arg $kind)),*
        ) -> export!(@answer $answer) {
            env.with_env(|env| -> Result<_, Failure> {
                $(let $arg = export!(@read $kind, $arg, env);)*
                let answer = $run;
                export!(@write $answer, answer, env)
            })
            .resolve::<ThrowRuntimeExAndDefault>()
        }
    };
    (@arg text) => { JString<'caller> };
    (@arg number) => { jlong };
    (@read text, $arg:ident, $env:ident) => { &$arg.try_to_string($env)? };
    (@read number, $arg:ident, $env:ident) => { $arg };
    (@answer text) => { JString<'caller> };
    (@answer number) => { jlong };
    (@answer int) => { jint };
    (@answer boolean) => { jboolean };
    (@answer nothing) => { () };
    (@write text, $value:ident, $env:ident) => { Ok(JString::from_str($env, $value?)?) };
    (@write number, $value:ident, $env:ident) => { Ok($value?) };
    (@write int, $value:ident, $env:ident) => { Ok($value) };
    (@write boolean, $value:ident, $env:ident) => { Ok($value?) };
    (@write nothing, $value:ident, $env:ident) => { Ok($value) };
}

export!(Java_com_requiem_app_core_NativeCore_create(config: text) -> number = crate::create(config));
export!(Java_com_requiem_app_core_NativeCore_restore(saved: text) -> number = crate::restore(saved));
export!(Java_com_requiem_app_core_NativeCore_handle(session: number, input: text) -> text = crate::handle(session, input));
export!(Java_com_requiem_app_core_NativeCore_snapshot(session: number) -> text = crate::snapshot(session));
export!(Java_com_requiem_app_core_NativeCore_view(session: number, known: number) -> text = crate::view(session, known.max(0) as u64));
export!(Java_com_requiem_app_core_NativeCore_save(session: number) -> text = crate::save(session));
export!(Java_com_requiem_app_core_NativeCore_upcoming(session: number, count: number) -> text = crate::upcoming(session, count.max(0) as usize));
export!(Java_com_requiem_app_core_NativeCore_release(session: number) -> nothing = crate::release(session));
export!(Java_com_requiem_app_core_NativeCore_copies() -> number = Ok::<_, crate::Error>(crate::copies()));
export!(Java_com_requiem_app_core_NativeCore_choose(copies: number, request: text, now: number) -> text = crate::choose(copies, request, now.max(0) as u64));
export!(Java_com_requiem_app_core_NativeCore_refused(copies: number, request: text, variant: text, now: number) -> text = crate::refused(copies, request, variant, now.max(0) as u64));
export!(Java_com_requiem_app_core_NativeCore_saves(request: text) -> boolean = crate::saves(request));
export!(Java_com_requiem_app_core_NativeCore_releaseCopies(copies: number) -> nothing = crate::release_copies(copies));
export!(Java_com_requiem_app_core_NativeCore_contractVersion() -> int = requiem_contract::CONTRACT_VERSION as jint);
