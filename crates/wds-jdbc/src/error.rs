use std::path::PathBuf;

pub type Result<T, E = Error> = std::result::Result<T, E>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "no Java runtime found ({0}); set WDS_JAVA_HOME or JAVA_HOME, or bundle a JRE in ./jre"
    )]
    JavaNotFound(String),

    #[error("failed to start the JVM: {0}")]
    JvmStart(String),

    #[error("driver jar not found: {}", .0.display())]
    DriverJarMissing(PathBuf),

    #[error("could not download the driver {jar} from {url}: {reason}")]
    DriverDownload {
        jar: String,
        url: String,
        reason: String,
    },

    #[error("no built-in driver matches the URL `{0}`; pass the driver class and jar explicitly")]
    UnknownDriver(String),

    #[error("driver `{0}` does not accept the URL `{1}`")]
    UrlNotAccepted(String, String),

    /// A Java exception thrown by JDBC, including its cause chain.
    #[error("{message}")]
    Java {
        message: String,
        /// The `SQLState` of the outermost `java.sql.SQLException`, if any.
        sql_state: Option<String>,
    },

    #[error("JNI error: {0}")]
    Jni(#[from] jni::errors::Error),

    /// A value read again is no longer where it was.
    #[error("{0}")]
    Gone(String),

    #[error("{0}")]
    Io(#[from] std::io::Error),
}
