//! SQL functions the store adds to DataFusion's own.
//!
//! [`Attribute`] is `attribute(attributes, key)`: one value out of a
//! record's `attributes` JSON object, so a query can filter and group by
//! an attribute (a metric's `outcome`, a span's `http.route`) without a
//! JSON extension.

use std::sync::Arc;

use datafusion::arrow::array::{Array, ArrayRef, AsArray, StringBuilder};
use datafusion::arrow::compute::cast;
use datafusion::arrow::datatypes::DataType;
use datafusion::common::{exec_err, Result};
use datafusion::logical_expr::{
    ColumnarValue, ScalarFunctionArgs, ScalarUDF, ScalarUDFImpl, Signature, Volatility,
};

/// `attribute(attributes, key)`: the value at `key` of the JSON object
/// `attributes`, as text.
///
/// A string answers itself, a number or boolean its JSON spelling, and
/// an array or object its JSON text. A missing key, a JSON `null`, a
/// `NULL` argument or text that is not a JSON object answers `NULL`.
#[derive(Debug, PartialEq, Eq, Hash)]
pub struct Attribute {
    /// Two text arguments.
    signature: Signature,
}

impl Attribute {
    /// The function's name in SQL.
    pub const NAME: &'static str = "attribute";

    /// The function, ready to register on a session.
    ///
    /// # Returns
    ///
    /// The `attribute` scalar function.
    pub fn udf() -> ScalarUDF {
        ScalarUDF::from(Self {
            signature: Signature::string(2, Volatility::Immutable),
        })
    }
}

impl ScalarUDFImpl for Attribute {
    fn name(&self) -> &str {
        Self::NAME
    }

    fn signature(&self) -> &Signature {
        &self.signature
    }

    fn return_type(&self, _arg_types: &[DataType]) -> Result<DataType> {
        Ok(DataType::Utf8)
    }

    fn invoke_with_args(&self, args: ScalarFunctionArgs) -> Result<ColumnarValue> {
        let scalars = args
            .args
            .iter()
            .all(|arg| matches!(arg, ColumnarValue::Scalar(_)));
        let arrays = ColumnarValue::values_to_arrays(&args.args)?;
        let [objects, keys] = arrays.as_slice() else {
            return exec_err!("attribute takes the attributes and a key");
        };
        let values = attribute_values(objects, keys)?;
        if scalars {
            let scalar = datafusion::common::ScalarValue::try_from_array(&values, 0)?;
            return Ok(ColumnarValue::Scalar(scalar));
        }
        Ok(ColumnarValue::Array(values))
    }
}

/// The value at each row's key of each row's object.
///
/// # Errors
///
/// When an argument cannot be read as text.
fn attribute_values(objects: &ArrayRef, keys: &ArrayRef) -> Result<ArrayRef> {
    let objects = cast(objects, &DataType::Utf8)?;
    let keys = cast(keys, &DataType::Utf8)?;
    let objects = objects.as_string::<i32>();
    let keys = keys.as_string::<i32>();
    let mut out = StringBuilder::with_capacity(objects.len(), objects.len() * 8);
    for row in 0..objects.len() {
        let value = if objects.is_null(row) || keys.is_null(row) {
            None
        } else {
            attribute_value(objects.value(row), keys.value(row))
        };
        out.append_option(value);
    }
    Ok(Arc::new(out.finish()))
}

/// The value at `key` of the JSON object `object`, as text: what
/// `attribute(object, key)` answers for one row.
///
/// The text comes from the query, so it may be anything; a caller can
/// write `attribute('<any text>', 'key')`.
///
/// # Arguments
///
/// * `object` - The JSON text of the record's attributes.
/// * `key` - The attribute to read.
///
/// # Returns
///
/// `None` when `object` is not a JSON object or `key` is missing or null.
pub fn attribute_value(object: &str, key: &str) -> Option<String> {
    let serde_json::Value::Object(mut map) = serde_json::from_str(object).ok()? else {
        return None;
    };
    match map.remove(key)? {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => Some(text),
        other => Some(other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_read_as_text() {
        let object = r#"{"outcome":"ok","code":200,"slow":false,"tags":["a"],"none":null}"#;
        assert_eq!(attribute_value(object, "outcome").as_deref(), Some("ok"));
        assert_eq!(attribute_value(object, "code").as_deref(), Some("200"));
        assert_eq!(attribute_value(object, "slow").as_deref(), Some("false"));
        assert_eq!(attribute_value(object, "tags").as_deref(), Some(r#"["a"]"#));
        assert_eq!(attribute_value(object, "none"), None);
        assert_eq!(attribute_value(object, "missing"), None);
        assert_eq!(attribute_value("[1]", "0"), None);
        assert_eq!(attribute_value("not json", "a"), None);
    }
}
