//! Minimal DER utilities for extracting the SubjectPublicKeyInfo from our
//! own device certificates. RUSBT generates self-signed ECDSA P-256
//! certificates (Go crypto/x509), so a compact, well-tested DER walk is
//! sufficient and avoids a heavyweight X.509 dependency. Any deviation
//! from the expected structure falls back to "no SPKI" (handshake fails).

/// DER TLV: (tag, content slice).
struct Tlv<'a> {
    tag: u8,
    content: &'a [u8],
}

fn parse_tlv(buf: &[u8]) -> Option<(Tlv<'_>, usize)> {
    if buf.len() < 2 {
        return None;
    }
    let tag = buf[0];
    let mut idx = 1;
    let first = buf[idx];
    idx += 1;
    let len = if first & 0x80 == 0 {
        first as usize
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || idx + n > buf.len() {
            return None;
        }
        let mut l = 0usize;
        for i in 0..n {
            l = (l << 8) | buf[idx + i] as usize;
        }
        idx += n;
        l
    };
    if idx + len > buf.len() {
        return None;
    }
    Some((
        Tlv {
            tag,
            content: &buf[idx..idx + len],
        },
        idx + len,
    ))
}

/// Extract the SubjectPublicKeyInfo DER bytes from an X.509 certificate:
/// Certificate ::= SEQUENCE { tbsCertificate, signatureAlgorithm, signature }
/// TBSCertificate ::= SEQUENCE { [0] version?, serial, signature, issuer,
/// validity, subject, subjectPublicKeyInfo, ... } — SPKI is the element
/// after subject.
pub fn extract_spki(der: &[u8]) -> Option<Vec<u8>> {
    let (cert, _) = parse_tlv(der)?;
    if cert.tag != 0x30 {
        return None;
    }
    let (tbs, _) = parse_tlv(cert.content)?;
    if tbs.tag != 0x30 {
        return None;
    }
    // Walk TBSCertificate children.
    let mut buf = tbs.content;
    let mut children: Vec<Tlv<'_>> = Vec::new();
    while !buf.is_empty() {
        let (tlv, used) = parse_tlv(buf)?;
        children.push(tlv);
        buf = &buf[used..];
    }
    // Index 0 may be an implicit [0] version (0xA0). Then: serial (0x02),
    // signature alg (0x30), issuer (0x30), validity (0x30), subject (0x30),
    // subjectPublicKeyInfo (0x30).
    let mut idx = 0;
    if children.first().map(|c| c.tag) == Some(0xA0) {
        idx = 1;
    }
    // serial INTEGER
    if children.get(idx)?.tag != 0x02 {
        return None;
    }
    idx += 1; // serial
    for _ in 0..3 {
        if children.get(idx)?.tag != 0x30 {
            return None;
        }
        idx += 1;
    } // signature alg, issuer, validity
    if children.get(idx)?.tag != 0x30 {
        return None;
    }
    idx += 1; // subject
    let spki = children.get(idx)?;
    if spki.tag != 0x30 {
        return None;
    }
    // Re-encode the SPKI TLV (tag + length + content).
    let content = spki.content;
    let len = content.len();
    let mut out = Vec::with_capacity(len + 6);
    out.push(0x30);
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xFF {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    }
    out.extend_from_slice(content);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Go crypto/x509-generated self-signed ECDSA P-256 certificate
    /// (subject CN=RUSBT Test) with its SPKI digest, used to pin the DER
    /// walk against the real generator.
    const TEST_CERT_PEM: &str = include_str!("testdata/testcert.pem");
    /// SHA-256 of the SPKI DER, printed by the certificate generator.
    const TEST_SPKI_SHA256: &str =
        "0a070828808b17729eb67212f38f061f471a1703519451a6667e27d5c3b8b14d";

    fn pem_to_der(pem: &str) -> Vec<u8> {
        let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        base64_decode(&b64).expect("valid base64")
    }

    fn base64_decode(s: &str) -> Option<Vec<u8>> {
        const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = Vec::new();
        let mut acc: u32 = 0;
        let mut bits = 0;
        for c in s.bytes() {
            if c == b'=' {
                break;
            }
            let v = T.iter().position(|t| *t == c)? as u32;
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
            }
        }
        Some(out)
    }

    #[test]
    fn extracts_spki_from_real_certificate() {
        let der = pem_to_der(TEST_CERT_PEM);
        let spki = extract_spki(&der).expect("SPKI extraction");
        // SPKI must start with SEQUENCE and contain an EC OID (1.2.840.10045.2.1).
        assert_eq!(spki[0], 0x30);
        let ec_oid = [0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01];
        assert!(
            spki.windows(ec_oid.len()).any(|w| w == ec_oid),
            "SPKI must contain the id-ecPublicKey OID"
        );
        // The extracted SPKI must hash to the digest the generator printed:
        // proves the walk reproduces cert.RawSubjectPublicKeyInfo exactly.
        let d = ring::digest::digest(&ring::digest::SHA256, &spki);
        let hexed: String = d.as_ref().iter().map(|b| format!("{:02x}", b)).collect();
        assert_eq!(hexed, TEST_SPKI_SHA256);
    }

    #[test]
    fn rejects_garbage() {
        assert!(extract_spki(b"").is_none());
        assert!(extract_spki(&[0x30, 0x00]).is_none());
        assert!(extract_spki(&[0xFF, 0xFF, 0xFF]).is_none());
    }
}
