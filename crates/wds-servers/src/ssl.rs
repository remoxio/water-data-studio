//! The SSL tab: a connection's TLS, as its driver's properties. They come
//! after the Driver tab's, so they win where both set one.

use serde::{Deserialize, Serialize};

/// Leaves TLS to the driver and the Driver tab.
pub const DEFAULT: &str = "Driver default";
pub const OFF: &str = "Off";
/// Encrypted, any certificate taken.
pub const REQUIRE: &str = "Require";
/// The certificate checked against the CA.
pub const VERIFY_CA: &str = "Verify CA";
/// The certificate and its host name checked.
pub const VERIFY_FULL: &str = "Verify Full";
/// SQL Server's TDS 8: TLS before anything else.
pub const STRICT: &str = "Strict (TDS 8)";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ssl {
    /// One of the type's [`Tls::modes`]; empty for [`DEFAULT`].
    pub mode: String,
    pub ca_file: String,
    pub cert_file: String,
    pub key_file: String,
    /// The key's or key store's password; sealed in the file.
    #[serde(skip)]
    pub password: String,
}

impl Ssl {
    pub fn is_default(&self) -> bool {
        self.mode.is_empty() || self.mode == DEFAULT
    }

    pub fn is_empty(&self) -> bool {
        self.is_default()
            && [
                &self.ca_file,
                &self.cert_file,
                &self.key_file,
                &self.password,
            ]
            .iter()
            .all(|s| s.trim().is_empty())
    }
}

/// What a server type's driver takes: its modes, and what each file is,
/// `None` where it takes none.
pub struct Tls {
    pub modes: &'static [&'static str],
    pub ca: Option<&'static str>,
    pub cert: Option<&'static str>,
    pub key: Option<&'static str>,
    pub password: Option<&'static str>,
}

pub fn tls(server_type: &str) -> Option<Tls> {
    const ALL: &[&str] = &[DEFAULT, OFF, REQUIRE, VERIFY_CA, VERIFY_FULL];
    Some(match server_type {
        "PostgreSQL" | "Apache Cloudberry" => Tls {
            modes: ALL,
            ca: Some("The CA's certificate, PEM"),
            cert: Some("The client's certificate, PEM"),
            key: Some("The client's key, PKCS-8 (.pk8) or PKCS-12 (.p12)"),
            password: Some("The key's password"),
        },
        "MS SQL Server" => Tls {
            modes: &[DEFAULT, OFF, REQUIRE, VERIFY_FULL, STRICT],
            ca: Some("A trust store (.jks, .p12), or with Strict the server's certificate (PEM)"),
            cert: None,
            key: None,
            password: Some("The trust store's password"),
        },
        "MySQL" => Tls {
            modes: ALL,
            ca: Some("A trust store with the CA's certificate (.jks, .p12)"),
            cert: Some("A key store with the client's certificate and key (.jks, .p12)"),
            key: None,
            password: Some("The stores' password"),
        },
        "MariaDB 10.x" => Tls {
            modes: ALL,
            ca: Some("The CA's or the server's certificate, PEM"),
            cert: Some("A key store with the client's certificate and key (.jks, .p12)"),
            key: None,
            password: Some("The key store's password"),
        },
        // TCPS: the General tab's port is the listener's TCPS one.
        "Oracle" => Tls {
            modes: &[DEFAULT, VERIFY_CA, VERIFY_FULL],
            ca: Some("A trust store (.p12, .jks, .sso)"),
            cert: Some("A key store with the client's certificate and key (.p12, .jks, .sso)"),
            key: None,
            password: Some("The stores' password"),
        },
        "DB2 - LUW 8.x/9.x/10.x/11.x" => Tls {
            modes: &[DEFAULT, VERIFY_CA],
            ca: Some(
                "The server's or CA's certificate (.arm, .pem), or a trust store (.jks, .p12)",
            ),
            cert: None,
            key: None,
            password: Some("The trust store's password"),
        },
        _ => return None,
    })
}

fn extension(path: &str) -> String {
    std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// A Java key store's type, by its file's extension.
fn store_type(path: &str) -> &'static str {
    match extension(path).as_str() {
        "p12" | "pfx" => "PKCS12",
        "sso" => "SSO",
        _ => "JKS",
    }
}

fn pem(path: &str) -> bool {
    matches!(extension(path).as_str(), "pem" | "crt" | "cer" | "arm")
}

/// A file as a URL, as MySQL's driver takes its stores.
fn file_url(path: &str) -> String {
    match path.starts_with('/') {
        true => format!("file:{path}"),
        false => format!("file:///{}", path.replace('\\', "/")),
    }
}

/// Whether `server_type`'s URL turns to TCPS.
pub fn tcps(server_type: &str, ssl: &Ssl) -> bool {
    server_type == "Oracle" && !ssl.is_default()
}

/// The driver properties `ssl` sets on `server_type`.
pub fn properties(server_type: &str, ssl: &Ssl) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if ssl.is_default() || tls(server_type).is_none() {
        return out;
    }
    let mut set = |name: &str, value: &str| out.push((name.to_owned(), value.to_owned()));
    let (ca, cert, key) = (
        ssl.ca_file.trim(),
        ssl.cert_file.trim(),
        ssl.key_file.trim(),
    );
    let password = ssl.password.as_str();
    let mode = ssl.mode.as_str();
    match server_type {
        "PostgreSQL" | "Apache Cloudberry" => {
            let sslmode = match mode {
                OFF => "disable",
                REQUIRE => "require",
                VERIFY_CA => "verify-ca",
                _ => "verify-full",
            };
            set("sslmode", sslmode);
            for (name, value) in [("sslrootcert", ca), ("sslcert", cert), ("sslkey", key)] {
                if !value.is_empty() {
                    set(name, value);
                }
            }
            if !password.is_empty() {
                set("sslpassword", password);
            }
        }
        "MS SQL Server" => {
            match mode {
                OFF => set("encrypt", "false"),
                REQUIRE => {
                    set("encrypt", "true");
                    set("trustServerCertificate", "true");
                }
                STRICT => set("encrypt", "strict"),
                _ => {
                    set("encrypt", "true");
                    set("trustServerCertificate", "false");
                }
            }
            if !ca.is_empty() && mode != OFF {
                match pem(ca) {
                    true => set("serverCertificate", ca),
                    false => {
                        set("trustStore", ca);
                        set("trustStoreType", store_type(ca));
                        if !password.is_empty() {
                            set("trustStorePassword", password);
                        }
                    }
                }
            }
        }
        "MySQL" => {
            let ssl_mode = match mode {
                OFF => "DISABLED",
                REQUIRE => "REQUIRED",
                VERIFY_CA => "VERIFY_CA",
                _ => "VERIFY_IDENTITY",
            };
            set("sslMode", ssl_mode);
            for (store, path) in [
                ("trustCertificateKeyStore", ca),
                ("clientCertificateKeyStore", cert),
            ] {
                if !path.is_empty() {
                    set(&format!("{store}Url"), &file_url(path));
                    set(&format!("{store}Type"), store_type(path));
                    if !password.is_empty() {
                        set(&format!("{store}Password"), password);
                    }
                }
            }
        }
        "MariaDB 10.x" => {
            let ssl_mode = match mode {
                OFF => "disable",
                REQUIRE => "trust",
                VERIFY_CA => "verify-ca",
                _ => "verify-full",
            };
            set("sslMode", ssl_mode);
            if !ca.is_empty() {
                set("serverSslCert", ca);
            }
            if !cert.is_empty() {
                set("keyStore", cert);
                set("keyStoreType", store_type(cert));
                if !password.is_empty() {
                    set("keyStorePassword", password);
                }
            }
        }
        "Oracle" => {
            let dn_match = if mode == VERIFY_FULL { "true" } else { "false" };
            set("oracle.net.ssl_server_dn_match", dn_match);
            for (store, path) in [("trustStore", ca), ("keyStore", cert)] {
                if !path.is_empty() {
                    set(&format!("javax.net.ssl.{store}"), path);
                    set(&format!("javax.net.ssl.{store}Type"), store_type(path));
                    if !password.is_empty() {
                        set(&format!("javax.net.ssl.{store}Password"), password);
                    }
                }
            }
        }
        "DB2 - LUW 8.x/9.x/10.x/11.x" => {
            set("sslConnection", "true");
            if !ca.is_empty() {
                match pem(ca) {
                    true => set("sslCertLocation", ca),
                    false => {
                        set("sslTrustStoreLocation", ca);
                        set("sslTrustStoreType", store_type(ca));
                        if !password.is_empty() {
                            set("sslTrustStorePassword", password);
                        }
                    }
                }
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(server_type: &str, ssl: Ssl) -> Vec<String> {
        properties(server_type, &ssl)
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect()
    }

    #[test]
    fn maps_modes_and_files_per_driver() {
        let ssl = |mode: &str, ca: &str, cert: &str| Ssl {
            mode: mode.into(),
            ca_file: ca.into(),
            cert_file: cert.into(),
            password: "pw".into(),
            ..Ssl::default()
        };
        assert!(props("PostgreSQL", ssl(DEFAULT, "/ca.pem", "")).is_empty());
        assert_eq!(
            props("PostgreSQL", ssl(VERIFY_FULL, "/ca.pem", "")),
            [
                "sslmode=verify-full",
                "sslrootcert=/ca.pem",
                "sslpassword=pw"
            ]
        );
        assert_eq!(
            props("MS SQL Server", ssl(REQUIRE, "", "")),
            ["encrypt=true", "trustServerCertificate=true"]
        );
        assert_eq!(
            props("MS SQL Server", ssl(STRICT, "/server.pem", "")),
            ["encrypt=strict", "serverCertificate=/server.pem"]
        );
        assert_eq!(
            props("MySQL", ssl(VERIFY_CA, "/trust.p12", "")),
            [
                "sslMode=VERIFY_CA",
                "trustCertificateKeyStoreUrl=file:/trust.p12",
                "trustCertificateKeyStoreType=PKCS12",
                "trustCertificateKeyStorePassword=pw"
            ]
        );
        assert_eq!(
            props("MariaDB 10.x", ssl(REQUIRE, "", "")),
            ["sslMode=trust"]
        );
        assert_eq!(
            props("Oracle", ssl(VERIFY_FULL, "/cwallet.sso", "")),
            [
                "oracle.net.ssl_server_dn_match=true",
                "javax.net.ssl.trustStore=/cwallet.sso",
                "javax.net.ssl.trustStoreType=SSO",
                "javax.net.ssl.trustStorePassword=pw"
            ]
        );
        assert_eq!(
            props(
                "DB2 - LUW 8.x/9.x/10.x/11.x",
                ssl(VERIFY_CA, "/db2.arm", "")
            ),
            ["sslConnection=true", "sslCertLocation=/db2.arm"]
        );
        assert!(props("Informix", ssl(REQUIRE, "", "")).is_empty());
        assert_eq!(file_url(r"C:\certs\t.jks"), "file:///C:/certs/t.jks");
    }
}
