#![no_std]
#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod deserialize;
pub mod error;
pub mod serialize;
pub mod write;

pub use deserialize::{Deserialize, Parser};
pub use error::{ParseError, ParseErrorDisplay, ParseErrorKind, WriteError};
pub use serialize::{Serialize, SerializeError, Serializer};
pub use write::{SizeCounter, SliceWriter, Write};

pub use deserialize::{parse_sized, parse_sized_as};
pub use serialize::{
    measure, stringify_sized, stringify_sized_as, stringify_sized_pretty, stringify_sized_pretty_as,
};

#[cfg(feature = "std")]
pub use serialize::{
    stringify, stringify_as, stringify_compact, stringify_compact_as, stringify_pretty,
    stringify_pretty_as, SmartSerializer,
};

#[cfg(feature = "std")]
pub use deserialize::{parse, parse_as};

#[cfg(feature = "derive")]
pub use nanojson_derive::{Deserialize, Serialize};
