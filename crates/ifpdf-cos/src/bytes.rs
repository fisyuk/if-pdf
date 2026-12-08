//! File bytes without copies: a shared buffer and ranges in it.
use std::fmt;
use std::ops::{Deref, Range};
use std::sync::Arc;

/// Input bytes. Inside is an `Arc<dyn AsRef<[u8]> + Send + Sync>`, so a memory mapping of the file
/// can later be supplied without changing the API.
#[derive(Clone)]
pub struct Bytes(Arc<dyn AsRef<[u8]> + Send + Sync>);

impl Bytes {
    /// The range of these bytes without a copy; a range past the end is empty.
    pub fn slice(&self, range: Range<usize>) -> Slice {
        Slice {
            bytes: self.clone(),
            range,
        }
    }
}

impl Bytes {
    /// The tail of these bytes from `from` without a copy: a file with garbage before `%PDF-` is
    /// read with offsets from `%` (ISO 32000-2 §7.5.2).
    pub(crate) fn tail(&self, from: usize) -> Bytes {
        Bytes(Arc::new(Tail {
            bytes: self.clone(),
            from,
        }))
    }
}

struct Tail {
    bytes: Bytes,
    from: usize,
}

impl AsRef<[u8]> for Tail {
    fn as_ref(&self) -> &[u8] {
        self.bytes.get(self.from..).unwrap_or_default()
    }
}

impl From<Vec<u8>> for Bytes {
    fn from(bytes: Vec<u8>) -> Self {
        Self(Arc::new(bytes))
    }
}

impl From<Arc<[u8]>> for Bytes {
    fn from(bytes: Arc<[u8]>) -> Self {
        Self(Arc::new(bytes))
    }
}

impl Deref for Bytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        (*self.0).as_ref()
    }
}

impl fmt::Debug for Bytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Bytes({} bytes)", self.len())
    }
}

impl PartialEq for Bytes {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Eq for Bytes {}

/// The range of [`Bytes`] without a copy.
#[derive(Clone)]
pub struct Slice {
    bytes: Bytes,
    range: Range<usize>,
}

impl Slice {
    /// The offset of the range in the file.
    pub fn range(&self) -> Range<usize> {
        self.range.clone()
    }

    pub fn bytes(&self) -> &Bytes {
        &self.bytes
    }
}

impl Deref for Slice {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.bytes.get(self.range.clone()).unwrap_or_default()
    }
}

impl fmt::Debug for Slice {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Slice({:?})", self.range)
    }
}

impl PartialEq for Slice {
    fn eq(&self, other: &Self) -> bool {
        self.range == other.range && **self == **other
    }
}

impl Eq for Slice {}
