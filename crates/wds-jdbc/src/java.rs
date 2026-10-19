//! Small helpers shared by the JNI call sites.

use jni::objects::{JObject, JString, JValue};
use jni::strings::JNIStr;
use jni::{Env, JavaVM, jni_sig, jni_str};

use crate::error::{Error, Result};

/// How many links of an exception's cause chain end up in an error message.
const MAX_CAUSES: usize = 8;

/// Runs `f` with the current thread attached to the JVM. A Java exception
/// thrown inside `f` comes back as [`Error::Java`].
pub(crate) fn with_env<T>(f: impl FnOnce(&mut Env) -> Result<T>) -> Result<T> {
    let vm = JavaVM::singleton()
        .map_err(|_| Error::JvmStart("the JVM is not running; call jvm::start() first".into()))?;
    vm.attach_current_thread(|env| f(env).map_err(|err| take_exception(env, err)))
}

/// Converts a pending Java exception into [`Error::Java`] and clears it, so
/// the caller can keep using JNI (e.g. to close resources). Any other error
/// is returned unchanged.
pub(crate) fn take_exception(env: &mut Env, err: Error) -> Error {
    if !matches!(err, Error::Jni(jni::errors::Error::JavaException)) {
        return err;
    }
    let Some(throwable) = env.exception_occurred() else {
        return err;
    };
    env.exception_clear();
    describe_throwable(env, throwable.into()).unwrap_or_else(|_| {
        env.exception_clear();
        err
    })
}

fn describe_throwable(env: &mut Env, throwable: JObject) -> Result<Error> {
    let sql_state = if env.is_instance_of(&throwable, jni_str!("java/sql/SQLException"))? {
        call_string(env, &throwable, jni_str!("getSQLState"))?
    } else {
        None
    };

    let mut chain = Vec::new();
    let mut current = throwable;
    while !current.is_null() && chain.len() < MAX_CAUSES {
        chain.push(call_string(env, &current, jni_str!("toString"))?.unwrap_or_default());
        let cause = env
            .call_method(
                &current,
                jni_str!("getCause"),
                jni_sig!("()Ljava/lang/Throwable;"),
                &[],
            )?
            .l()?;
        if env.is_same_object(&cause, &current)? {
            break;
        }
        current = cause;
    }

    Ok(Error::Java {
        message: chain.join("\n  caused by: "),
        sql_state,
    })
}

/// Calls a no-argument method returning `java.lang.String`.
pub(crate) fn call_string(env: &mut Env, obj: &JObject, method: &JNIStr) -> Result<Option<String>> {
    let value = env
        .call_method(obj, method, jni_sig!("()Ljava/lang/String;"), &[])?
        .l()?;
    Ok(to_rust_string(env, value)?)
}

/// Calls a method taking one `int` and returning `java.lang.String`.
pub(crate) fn call_string_at(
    env: &mut Env,
    obj: &JObject,
    method: &JNIStr,
    index: i32,
) -> Result<Option<String>> {
    let value = env
        .call_method(
            obj,
            method,
            jni_sig!("(I)Ljava/lang/String;"),
            &[JValue::Int(index)],
        )?
        .l()?;
    Ok(to_rust_string(env, value)?)
}

/// Converts a reference returned from a method declared to return
/// `java.lang.String`; `null` becomes `None`.
pub(crate) fn to_rust_string(env: &Env, value: JObject) -> jni::errors::Result<Option<String>> {
    if value.is_null() {
        return Ok(None);
    }
    // SAFETY: callers only pass references whose static Java type is String.
    let string = unsafe { JString::from_raw(env, value.into_raw()) };
    string.try_to_string(env).map(Some)
}
