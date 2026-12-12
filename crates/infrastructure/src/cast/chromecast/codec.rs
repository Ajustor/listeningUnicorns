//! Codec du message Cast v2 (CastMessage protobuf), écrit à la main.

#[derive(Debug, Clone, PartialEq)]
pub struct CastMessage {
    pub source: String,
    pub destination: String,
    pub namespace: String,
    pub payload: String,
}

/// Taille maximale d'une trame acceptée par le canal.
pub const MAX_FRAME: usize = 64 * 1024;

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

fn put_str(out: &mut Vec<u8>, tag: u8, s: &str) {
    out.push(tag);
    put_varint(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// Trame complète : longueur big-endian sur 4 octets puis le protobuf.
pub fn encode(m: &CastMessage) -> Vec<u8> {
    let mut body = vec![0x08, 0x00]; // protocol_version = 0
    put_str(&mut body, 0x12, &m.source);
    put_str(&mut body, 0x1a, &m.destination);
    put_str(&mut body, 0x22, &m.namespace);
    body.extend_from_slice(&[0x28, 0x00]); // payload_type = STRING
    put_str(&mut body, 0x32, &m.payload);
    let mut out = (body.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    out
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64, String> {
    let mut v: u64 = 0;
    for shift in (0..64).step_by(7) {
        let b = *buf.get(*pos).ok_or("varint tronqué")?;
        *pos += 1;
        v |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err("varint trop long".into())
}

fn read_bytes<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a [u8], String> {
    let len = usize::try_from(read_varint(buf, pos)?).map_err(|_| "longueur invalide")?;
    let end = pos
        .checked_add(len)
        .filter(|&e| e <= buf.len())
        .ok_or("champ tronqué")?;
    let s = &buf[*pos..end];
    *pos = end;
    Ok(s)
}

/// Décode le protobuf seul (sans les 4 octets de longueur).
pub fn decode(body: &[u8]) -> Result<CastMessage, String> {
    let mut m = CastMessage {
        source: String::new(),
        destination: String::new(),
        namespace: String::new(),
        payload: String::new(),
    };
    let mut pos = 0;
    while pos < body.len() {
        let tag = read_varint(body, &mut pos)?;
        let (field, wire) = (tag >> 3, tag & 7);
        match wire {
            0 => {
                read_varint(body, &mut pos)?;
            }
            1 | 5 => {
                let n = if wire == 1 { 8 } else { 4 };
                pos = pos
                    .checked_add(n)
                    .filter(|&e| e <= body.len())
                    .ok_or("champ tronqué")?;
            }
            2 => {
                let bytes = read_bytes(body, &mut pos)?;
                let target = match field {
                    2 => Some(&mut m.source),
                    3 => Some(&mut m.destination),
                    4 => Some(&mut m.namespace),
                    6 => Some(&mut m.payload),
                    _ => None, // dont payload_binary (7) : ignoré
                };
                if let Some(t) = target {
                    *t = std::str::from_utf8(bytes)
                        .map_err(|_| "chaîne non UTF-8")?
                        .to_string();
                }
            }
            w => return Err(format!("type de fil non supporté : {w}")),
        }
    }
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hb() -> CastMessage {
        CastMessage {
            source: "sender-0".into(),
            destination: "receiver-0".into(),
            namespace: "urn:x-cast:com.google.cast.tp.heartbeat".into(),
            payload: r#"{"type":"PING"}"#.into(),
        }
    }

    #[test]
    fn encodes_known_bytes() {
        let f = encode(&hb());
        let n = u32::from_be_bytes([f[0], f[1], f[2], f[3]]) as usize;
        assert_eq!(n, f.len() - 4);
        assert_eq!(
            &f[4..4 + 14],
            &[0x08, 0x00, 0x12, 0x08, b's', b'e', b'n', b'd', b'e', b'r', b'-', b'0', 0x1a, 0x0a]
        );
    }

    #[test]
    fn round_trips() {
        let mut m = hb();
        m.payload = "x".repeat(300);
        let f = encode(&m);
        assert_eq!(decode(&f[4..]).unwrap(), m);
    }

    #[test]
    fn skips_unknown_fields() {
        let m = hb();
        let f = encode(&m);
        let body = &f[4..];
        // Insère un champ 9 varint (tag 0x48, valeur 5) avant le champ 6 (tag 0x32).
        let pos = body.iter().rposition(|&b| b == 0x32).unwrap();
        let mut v = body[..pos].to_vec();
        v.extend_from_slice(&[0x48, 0x05]);
        v.extend_from_slice(&body[pos..]);
        assert_eq!(decode(&v).unwrap(), m);
    }

    #[test]
    fn truncated_input_is_an_error() {
        let f = encode(&hb());
        let body = &f[4..];
        assert!(decode(&body[..body.len() - 3]).is_err());
    }

    #[test]
    fn payload_not_utf8_is_an_error() {
        let body = [0x32, 0x02, 0xff, 0xfe];
        assert!(decode(&body).is_err());
    }
}
