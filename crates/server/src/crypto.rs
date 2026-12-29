use aes_gcm::{Aes256Gcm, KeyInit, Nonce, aead::Aead};
use anyhow::{Context, Result, anyhow};
use base64::{Engine as _, engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD}};
use rcgen::{BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair, KeyUsagePurpose, SanType};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use std::sync::Arc;

/// Mã hoá bí mật trước khi ghi vào metadata DB.
#[derive(Clone)]
pub struct Vault(Arc<Aes256Gcm>);

impl Vault {
    pub fn new(key: &[u8; 32]) -> Self {
        Self(Arc::new(Aes256Gcm::new(key.into())))
    }
    pub fn seal(&self, plain: &str) -> String {
        let nonce: [u8; 12] = rand::random();
        let ct = self.0.encrypt(&Nonce::from(nonce), plain.as_bytes()).expect("AES-GCM không lỗi với dữ liệu ngắn");
        STANDARD.encode([nonce.as_slice(), &ct].concat())
    }
    pub fn open(&self, sealed: &str) -> Result<String> {
        let raw = STANDARD.decode(sealed)?;
        let (nonce, ct) = raw.split_at_checked(12).context("bản mã quá ngắn")?;
        let nonce: [u8; 12] = nonce.try_into()?;
        let pt = self.0.decrypt(&Nonce::from(nonce), ct)
            .map_err(|_| anyhow!("không giải mã được bí mật, kiểm tra VDB_MASTER_KEY"))?;
        Ok(String::from_utf8(pt)?)
    }
}

/// Mật khẩu chỉ gồm chữ và số nên an toàn khi đưa vào SQL, URL và file cấu hình.
pub fn password() -> String {
    const SET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let body: String = (0..28).map(|_| SET[rand::random_range(0..SET.len())] as char).collect();
    // OpenSearch đòi đủ loại ký tự; phần đuôi cố định bảo đảm điều đó mà không giảm entropy.
    format!("{body}Aa7")
}

pub fn token() -> String {
    URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}
pub fn hash(s: &str) -> Vec<u8> {
    Sha256::digest(s.as_bytes()).to_vec()
}
pub fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

/// CA nội bộ ký chứng thư TLS cho mọi instance.
#[derive(Clone)]
pub struct Ca {
    pub cert_pem: String,
    key_pem: String,
}

pub struct Leaf {
    pub cert: String,
    pub key: String,
}

impl Ca {
    pub async fn load_or_create(db: &PgPool, vault: &Vault) -> Result<Self> {
        let mut params = CertificateParams::default();
        params.distinguished_name.push(DnType::OrganizationName, "HiTechCloud");
        params.distinguished_name.push(DnType::CommonName, "HiTechCloud vDB CA");
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        params.not_before = rcgen::date_time_ymd(2026, 1, 1);
        params.not_after = rcgen::date_time_ymd(2046, 1, 1);
        let key = KeyPair::generate()?;
        let cert = params.self_signed(&key)?;
        let fresh = serde_json::json!({"cert": cert.pem(), "key": key.serialize_pem()}).to_string();
        // Nhiều tiến trình khởi động cùng lúc vẫn dùng chung CA ghi được đầu tiên.
        sqlx::query("INSERT INTO settings (key, value) VALUES ('ca', $1) ON CONFLICT DO NOTHING")
            .bind(vault.seal(&fresh)).execute(db).await?;
        let sealed: String = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'ca'").fetch_one(db).await?;
        let v: serde_json::Value = serde_json::from_str(&vault.open(&sealed)?)?;
        let get = |k: &str| v[k].as_str().map(str::to_string).context("bản ghi CA hỏng");
        Ok(Self { cert_pem: get("cert")?, key_pem: get("key")? })
    }

    pub fn issue(&self, cn: &str, sans: &[String]) -> Result<Leaf> {
        use chrono::Datelike;
        let key = KeyPair::generate()?;
        let mut p = CertificateParams::default();
        p.distinguished_name.push(DnType::CommonName, cn);
        for s in sans {
            p.subject_alt_names.push(match s.parse() {
                Ok(ip) => SanType::IpAddress(ip),
                Err(_) => SanType::DnsName(s.as_str().try_into()?),
            });
        }
        p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth, ExtendedKeyUsagePurpose::ClientAuth];
        p.use_authority_key_identifier_extension = true;
        let y = chrono::Utc::now().year();
        p.not_before = rcgen::date_time_ymd(y - 1, 1, 1);
        p.not_after = rcgen::date_time_ymd(y + 5, 1, 1);
        let issuer = Issuer::from_ca_cert_pem(&self.cert_pem, KeyPair::from_pem(&self.key_pem)?)?;
        Ok(Leaf { cert: p.signed_by(&key, &issuer)?.pem(), key: key.serialize_pem() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn vault_roundtrip_and_tamper() {
        let v = Vault::new(&[7; 32]);
        let s = v.seal("bí mật");
        assert_eq!(v.open(&s).unwrap(), "bí mật");
        assert_ne!(s, v.seal("bí mật"));
        assert!(Vault::new(&[8; 32]).open(&s).is_err());
        assert!(v.open("AAAA").is_err());
        assert!(password().bytes().all(|b| b.is_ascii_alphanumeric()));
    }
}
