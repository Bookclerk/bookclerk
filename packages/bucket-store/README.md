# @bookclerk/bucket-store

The S3 bucket code the R2 and S3 destination plugins share, and the AWS
signing the CloudWatch observability plugin uses too, as TypeScript source
each guest bundles into its own `modules/index.js` at build time:

- `sigv4`: AWS Signature Version 4 request signing.
- `aws-credentials`: the AWS default credential chain (keys, the shared
  files, the ECS and EC2 roles), from what the host hands over.
- `aws-config`: readers for the shared credentials and config files and
  the instance credentials replies.
- `store`: a bucket behind an S3 API as an SDK `ObjectStore`, with
  conditional writes, multipart uploads and integrity sidecars.
- `s3-xml`: readers for the S3 replies the store uses.
- `body` and `hash`: request bodies and SHA-256 helpers.

Nothing here loads at run time on its own; the host provides only the plugin
SDK. The R2 and S3 guests' tests and fuzz targets cover this package
(`crates/bookclerk-plugins/optional/destination-r2/test/` and
`destination-s3/test/`).
