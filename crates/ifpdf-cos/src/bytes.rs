//! File bytes without copies: a shared buffer and ranges in it.
use std::fmt;
use std::ops::{Deref, Range};
use std::sync::Arc;

/// Input bytes. Inside is an `Arc<dyn AsRef<[u8]> + Send + Sync>`: a memory mapping of the file
/// is supplied by [`Bytes::from_owner`].
#[derive(Clone)]
pub struct Bytes(Arc<dyn AsRef<[u8]> + Send + Sync>);

impl Bytes {
    /// Bytes over memory another owner holds, without a copy: a memory mapping of the file kept
    /// by the caller, or a buffer shared with it. The engine reads `owner.as_ref()` whenever it
    /// needs the bytes, so the owner must give the same bytes on every call while any `Bytes` or
    /// [`Slice`] made from it lives; a mapping whose file is truncated or changed meanwhile is the
    /// caller's risk.
    ///
    /// ```
    /// use std::sync::Arc;
    /// use ifpdf_cos::Bytes;
    ///
    /// let buffer = Arc::new(b"%PDF-1.7".to_vec());
    /// let owner: Arc<dyn AsRef<[u8]> + Send + Sync> = buffer.clone();
    /// let bytes = Bytes::from_owner(owner);
    /// assert_eq!(&bytes[..5], b"%PDF-");
    /// // No copy: the bytes are the owner's memory.
    /// assert_eq!(bytes.as_ptr(), buffer.as_ptr());
    /// ```
    pub fn from_owner(owner: Arc<dyn AsRef<[u8]> + Send + Sync>) -> Bytes {
        Self(owner)
    }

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
