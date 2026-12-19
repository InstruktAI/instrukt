//! Shared ephemeral RSA-2048 PKCS#8 key generator for Teams integration tests.

use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der};
use aws_lc_rs::rsa::{KeyPair as RsaKeyPair, KeySize};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

pub fn generate_rsa_keypair() -> Result<(RsaKeyPair, String), Box<dyn std::error::Error>> {
    let key_pair = RsaKeyPair::generate(KeySize::Rsa2048)
        .map_err(|_| std::io::Error::other("RSA generation failed"))?;
    let pkcs8: Pkcs8V1Der<'static> = key_pair
        .as_der()
        .map_err(|_| std::io::Error::other("PKCS8 export failed"))?;
    let b64 = STANDARD.encode(pkcs8.as_ref());
    let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
    for chunk in b64.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk)?);
        pem.push('\n');
    }
    pem.push_str("-----END PRIVATE KEY-----\n");
    Ok((key_pair, pem))
}
