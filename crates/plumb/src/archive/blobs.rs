//! The object storage that holds snapshot file blobs, reached only by the Archive. It speaks the
//! S3 API with AWS Signature Version 4, path-style.

use chrono::Utc;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256};

use crate::config::BlobsConfig;
use crate::shared::secret;

pub struct BlobStore {
    endpoint: String,
    region: String,
    bucket: String,
    access_key: String,
    secret_key: String,
    http: reqwest::Client,
}

type HmacSha256 = Hmac<Sha256>;

fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("any key length");
    mac.update(data.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

impl BlobStore {
    pub async fn open(config: &BlobsConfig) -> Result<Self, String> {
        let store = Self {
            endpoint: config.endpoint.trim_end_matches('/').to_string(),
            region: config.region.clone(),
            bucket: config.bucket.clone(),
            access_key: config.access_key_id.clone(),
            secret_key: secret::resolve(&config.secret_access_key_ref)?
                .trim()
                .to_string(),
            // A request is signed for this endpoint and no other.
            http: reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|e| e.to_string())?,
        };
        let status = store
            .send(reqwest::Method::PUT, "", Vec::new())
            .await?
            .status();
        // 409: the bucket exists already, which is what we want.
        if !(status.is_success() || status.as_u16() == 409) {
            return Err(format!(
                "blob store: cannot create bucket {}: {status}",
                store.bucket
            ));
        }
        Ok(store)
    }

    pub async fn put(&self, key: &str, bytes: Vec<u8>) -> Result<(), String> {
        let response = self.send(reqwest::Method::PUT, key, bytes).await?;
        if response.status().is_success() {
            Ok(())
        } else {
            Err(format!("blob store: put {key}: {}", response.status()))
        }
    }

    pub async fn get(&self, key: &str) -> Result<Vec<u8>, String> {
        let response = self.send(reqwest::Method::GET, key, Vec::new()).await?;
        if !response.status().is_success() {
            return Err(format!("blob store: get {key}: {}", response.status()));
        }
        response
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| e.to_string())
    }

    async fn send(
        &self,
        method: reqwest::Method,
        key: &str,
        body: Vec<u8>,
    ) -> Result<reqwest::Response, String> {
        let path = if key.is_empty() {
            format!("/{}", self.bucket)
        } else {
            format!("/{}/{}", self.bucket, key)
        };
        let host = self
            .endpoint
            .split("://")
            .nth(1)
            .unwrap_or(&self.endpoint)
            .to_string();
        let now = Utc::now();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let date = now.format("%Y%m%d").to_string();
        let payload_hash = hex::encode(Sha256::digest(&body));
        let canonical = format!(
            "{}\n{}\n\nhost:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n\nhost;x-amz-content-sha256;x-amz-date\n{payload_hash}",
            method.as_str(),
            path
        );
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            hex::encode(Sha256::digest(canonical.as_bytes()))
        );
        let mut key_bytes = hmac(format!("AWS4{}", self.secret_key).as_bytes(), &date);
        for part in [self.region.as_str(), "s3", "aws4_request"] {
            key_bytes = hmac(&key_bytes, part);
        }
        let signature = hex::encode(hmac(&key_bytes, &to_sign));
        let authorization = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders=host;x-amz-content-sha256;x-amz-date, Signature={signature}",
            self.access_key
        );
        self.http
            .request(method, format!("{}{}", self.endpoint, path))
            .header("x-amz-date", amz_date)
            .header("x-amz-content-sha256", payload_hash)
            .header("authorization", authorization)
            .body(body)
            .send()
            .await
            .map_err(|e| format!("blob store unreachable: {e}"))
    }
}
