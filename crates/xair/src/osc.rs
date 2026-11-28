//! Mensajes OSC mínimos: lo justo para hablar con una mesa X AIR (enteros, flotantes, texto y blobs).

#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    I(i32),
    F(f32),
    S(String),
    B(Vec<u8>),
}

impl Arg {
    pub fn as_f32(&self) -> Option<f32> {
        match self {
            Arg::F(v) => Some(*v),
            Arg::I(v) => Some(*v as f32),
            _ => None,
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Arg::I(v) => Some(*v),
            Arg::F(v) => Some(*v as i32),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Arg::S(s) => Some(s),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Msg {
    pub addr: String,
    pub args: Vec<Arg>,
}

impl Msg {
    pub fn new(addr: impl Into<String>, args: Vec<Arg>) -> Self {
        Self { addr: addr.into(), args }
    }
}

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn put_str(v: &mut Vec<u8>, s: &str) {
    v.extend_from_slice(s.as_bytes());
    v.push(0);
    pad4(v);
}

pub fn encode(m: &Msg) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    put_str(&mut out, &m.addr);
    let mut tags = String::from(",");
    for a in &m.args {
        tags.push(match a {
            Arg::I(_) => 'i',
            Arg::F(_) => 'f',
            Arg::S(_) => 's',
            Arg::B(_) => 'b',
        });
    }
    put_str(&mut out, &tags);
    for a in &m.args {
        match a {
            Arg::I(v) => out.extend_from_slice(&v.to_be_bytes()),
            Arg::F(v) => out.extend_from_slice(&v.to_be_bytes()),
            Arg::S(s) => put_str(&mut out, s),
            Arg::B(b) => {
                out.extend_from_slice(&(b.len() as i32).to_be_bytes());
                out.extend_from_slice(b);
                pad4(&mut out);
            }
        }
    }
    out
}

fn read_str(buf: &[u8], pos: &mut usize) -> Option<String> {
    let start = *pos;
    let end = start + buf.get(start..)?.iter().position(|&b| b == 0)?;
    let s = String::from_utf8_lossy(&buf[start..end]).to_string();
    *pos = (end + 1 + 3) & !3;
    Some(s)
}

fn read4(buf: &[u8], pos: &mut usize) -> Option<[u8; 4]> {
    let b: [u8; 4] = buf.get(*pos..*pos + 4)?.try_into().ok()?;
    *pos += 4;
    Some(b)
}

/// Interpreta un paquete. Devuelve `None` si está mal formado (nunca entra en pánico).
pub fn decode(buf: &[u8]) -> Option<Msg> {
    if buf.first() != Some(&b'/') {
        return None; // los «bundles» no se usan aquí
    }
    let mut pos = 0;
    let addr = read_str(buf, &mut pos)?;
    if pos >= buf.len() {
        return Some(Msg { addr, args: vec![] });
    }
    let tags = read_str(buf, &mut pos)?;
    let mut args = Vec::new();
    for t in tags.strip_prefix(',')?.chars() {
        match t {
            'i' => args.push(Arg::I(i32::from_be_bytes(read4(buf, &mut pos)?))),
            'f' => args.push(Arg::F(f32::from_be_bytes(read4(buf, &mut pos)?))),
            's' => args.push(Arg::S(read_str(buf, &mut pos)?)),
            'b' => {
                let n = i32::from_be_bytes(read4(buf, &mut pos)?);
                if n < 0 {
                    return None;
                }
                let n = n as usize;
                let data = buf.get(pos..pos + n)?.to_vec();
                pos = (pos + n + 3) & !3;
                args.push(Arg::B(data));
            }
            'T' => args.push(Arg::I(1)),
            'F' => args.push(Arg::I(0)),
            'N' | 'I' => {}
            _ => return None,
        }
    }
    Some(Msg { addr, args })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_y_vuelta_con_todos_los_tipos() {
        let m = Msg::new(
            "/ch/01/mix/fader",
            vec![Arg::F(0.75), Arg::I(-3), Arg::S("Bombo".into()), Arg::B(vec![1, 2, 3, 4, 5])],
        );
        let bytes = encode(&m);
        assert_eq!(bytes.len() % 4, 0);
        assert_eq!(decode(&bytes), Some(m));
    }

    #[test]
    fn formato_exacto_de_un_mensaje_conocido() {
        // Ejemplo de la especificación OSC: /oscillator/4/frequency ,f 440.0
        let m = Msg::new("/oscillator/4/frequency", vec![Arg::F(440.0)]);
        let b = encode(&m);
        assert_eq!(&b[..24], b"/oscillator/4/frequency\0");
        assert_eq!(&b[24..28], b",f\0\0");
        assert_eq!(&b[28..32], &[0x43, 0xDC, 0x00, 0x00]);
    }

    #[test]
    fn consulta_sin_argumentos() {
        let b = encode(&Msg::new("/xinfo", vec![]));
        assert_eq!(decode(&b), Some(Msg::new("/xinfo", vec![])));
        // Sin etiqueta de tipos (OSC antiguo)
        assert_eq!(decode(b"/xinfo\0\0"), Some(Msg::new("/xinfo", vec![])));
    }

    #[test]
    fn paquetes_malos_no_rompen_nada() {
        assert_eq!(decode(b""), None);
        assert_eq!(decode(b"hola"), None);
        assert_eq!(decode(b"/a\0\0,i\0\0\x00"), None); // entero truncado
        assert_eq!(decode(b"/a\0\0,b\0\0\x7f\xff\xff\xff"), None); // blob enorme
        assert_eq!(decode(b"/a\0\0,b\0\0\xff\xff\xff\xff"), None); // longitud negativa
        assert_eq!(decode(b"/a\0\0,q\0\0"), None); // tipo desconocido
        assert_eq!(decode(b"/sin-fin"), None); // sin terminador
        for n in 0..64u8 {
            let junk: Vec<u8> = (0..n).map(|i| i.wrapping_mul(37)).collect();
            let _ = decode(&junk);
        }
    }

    #[test]
    fn conversiones_de_argumentos() {
        assert_eq!(Arg::I(3).as_f32(), Some(3.0));
        assert_eq!(Arg::F(2.7).as_i32(), Some(2));
        assert_eq!(Arg::S("x".into()).as_str(), Some("x"));
        assert_eq!(Arg::S("x".into()).as_f32(), None);
    }
}
