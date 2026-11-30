# @bookclerk/bucket-store

The S3 bucket code the R2 and S3 destination plugins share, as TypeScript
source both guests bundle into their own `modules/index.js` at build time:

- `sigv4`: AWS Signature Version 4 request signing.
- `store`: a bucket behind an S3 API as an SDK `ObjectStore`, with
  conditional writes, multipart uploads and integrity sidecars.
- `s3-xml`: readers for the S3 replies the store uses.
- `body` and `hash`: request bodies and SHA-256 helpers.

Nothing here loads at run time on its own; the host provides only the plugin
SDK. The R2 guest's tests and fuzz targets cover this package
(`crates/bookclerk-plugins/optional/destination-r2/test/`).
