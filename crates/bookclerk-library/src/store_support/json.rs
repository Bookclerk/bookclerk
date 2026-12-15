//! JSON helpers the store and the control plane share: strict object
//! reads for request and document bodies, and cutting a JSON text into
//! pieces that fit one database cell.

use serde::Deserialize;

/// Reads `T` from a JSON object and nothing else: a derived struct would
/// also take its fields positionally from an array.
///
/// # Arguments
///
/// * `deserializer` - The body's deserializer.
/// * `expecting` - What the error says was expected.
///
/// # Errors
///
/// Returns the deserializer's error for anything but an object `T` reads.
pub fn from_object<'de, D, T>(
    deserializer: D,
    expecting: &'static str,
) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    /// Accepts a map and nothing else.
    struct ObjectOnly<T> {
        /// What the error says was expected.
        expecting: &'static str,
        /// The type read from the map.
        target: std::marker::PhantomData<T>,
    }

    impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for ObjectOnly<T> {
        type Value = T;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.expecting)
        }

        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            map: A,
        ) -> std::result::Result<T, A::Error> {
            T::deserialize(serde::de::value::MapAccessDeserializer::new(map))
        }
    }

    deserializer.deserialize_map(ObjectOnly {
        expecting,
        target: std::marker::PhantomData,
    })
}

/// Cuts `json` into pieces of at most `width` bytes (never below 4, the
/// widest character), each ending on a character boundary.
pub fn cut(json: &str, width: usize) -> Vec<&str> {
    let width = width.max(4);
    let mut pieces = Vec::new();
    let mut rest = json;
    while !rest.is_empty() {
        let mut end = width.min(rest.len());
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        let (piece, tail) = rest.split_at(end);
        pieces.push(piece);
        rest = tail;
    }
    pieces
}
