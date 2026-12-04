#![no_std]

use nanojson::{
    Deserialize, ParseError, ParseErrorKind, Parser, Serialize, SerializeError, Serializer, Write,
};

struct StringArray<const N: usize> {
    buf: [u8; N],
    len: usize,
}

#[derive(Serialize, Deserialize, Debug)]
struct MyStruct {
    num: f32,
    name: StringArray<32>,
}

fn main() {
    // Parse a JSON string into a struct
    let json = r#"{"num": 34.2, "name": "hello"}"#;
    let my_struct = nanojson::parse_sized::<MyStruct>(&mut [0; 256], json.as_bytes());

    if let Err(e) = my_struct {
        panic!("Failed to parse. Error:\n{}", e.display_with_source(json));
    }
    if let Ok(my_struct) = my_struct {
        // Change the fields and turn back into a JSON string again
        let my_struct2 = MyStruct {
            num: 420.5,
            name: StringArray::try_from("world").unwrap(),
        };

        let mut buf = [0; 256];
        if let Ok(json) = nanojson::stringify_sized(&mut buf, &my_struct2) {
            // Use panic! to print the parsed struct and the JSON string since
            // we are in no_std land
            panic!("Parsed: {my_struct:?}\nJSON: {}", json);
        }
    }
}

impl<const N: usize> TryFrom<&str> for StringArray<N> {
    type Error = &'static str;
    fn try_from(s: &str) -> Result<Self, Self::Error> {
        let mut buf = [0; N];
        if s.len() >= N {
            return Err("String too large");
        }
        buf[..s.len()].copy_from_slice(s.as_bytes());
        Ok(StringArray { buf, len: s.len() })
    }
}

impl<const N: usize> core::fmt::Debug for StringArray<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(core::str::from_utf8(&self.buf[..self.len]).unwrap())
    }
}

impl<const N: usize> Serialize for StringArray<N> {
    fn serialize<W: Write>(
        &self,
        json: &mut Serializer<W>,
    ) -> Result<(), SerializeError<W::Error>> {
        json.string_bytes(&self.buf[..self.len])
    }
}

impl<'src, const N: usize> Deserialize<'src> for StringArray<N> {
    fn deserialize<'buf>(json: &mut Parser<'src, 'buf>) -> Result<Self, ParseError> {
        let s = json.string()?;
        let len = s.len();
        if len > N {
            let offset = json.error_offset() + N - len;
            return Err(ParseError {
                kind: ParseErrorKind::StringBufferOverflow,
                offset,
            });
        }
        let mut buf = [0; N];
        buf[..s.len()].copy_from_slice(s.as_bytes());
        Ok(StringArray { buf, len: s.len() })
    }
}
