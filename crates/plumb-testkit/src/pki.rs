//! A throwaway certificate authority per scenario: the fake trusted edge's server certificate
//! and the client certificate plumb's review service presents to it.

use std::path::{Path, PathBuf};

use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair};

pub struct Pki {
    pub ca_pem: String,
    pub server_cert_pem: String,
    pub server_key_pem: String,
    /// The certificate and key plumb presents, in one PEM.
    pub client_pem: String,
    pub ca_path: PathBuf,
    pub client_path: PathBuf,
}

impl Pki {
    /// Issue a CA, a server certificate for 127.0.0.1 and localhost, and a client certificate,
    /// and write the CA and the client PEM into `dir`.
    pub fn issue(dir: &Path) -> Result<Self, String> {
        let err = |e: rcgen::Error| e.to_string();
        let ca_key = KeyPair::generate().map_err(err)?;
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).map_err(err)?;
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params
            .distinguished_name
            .push(DnType::CommonName, "plumb test CA");
        let ca = ca_params.self_signed(&ca_key).map_err(err)?;

        let server_key = KeyPair::generate().map_err(err)?;
        let mut server_params =
            CertificateParams::new(vec!["127.0.0.1".to_string(), "localhost".to_string()])
                .map_err(err)?;
        server_params
            .distinguished_name
            .push(DnType::CommonName, "fake sluice trusted edge");
        server_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let server = server_params
            .signed_by(&server_key, &ca, &ca_key)
            .map_err(err)?;

        let client_key = KeyPair::generate().map_err(err)?;
        let mut client_params = CertificateParams::new(Vec::<String>::new()).map_err(err)?;
        client_params
            .distinguished_name
            .push(DnType::CommonName, "plumb review service");
        client_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ClientAuth];
        let client = client_params
            .signed_by(&client_key, &ca, &ca_key)
            .map_err(err)?;

        let ca_pem = ca.pem();
        let client_pem = format!("{}{}", client.pem(), client_key.serialize_pem());
        let ca_path = dir.join("sluice-ca.pem");
        let client_path = dir.join("sluice-client.pem");
        std::fs::write(&ca_path, &ca_pem).map_err(|e| e.to_string())?;
        std::fs::write(&client_path, &client_pem).map_err(|e| e.to_string())?;
        Ok(Self {
            ca_pem,
            server_cert_pem: server.pem(),
            server_key_pem: server_key.serialize_pem(),
            client_pem,
            ca_path,
            client_path,
        })
    }
}
