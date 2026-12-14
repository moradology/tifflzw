# Releasing

## Release verification

Before tagging, run the [oracle workflow](https://github.com/moradology/tifflzw/actions/workflows/oracle.yml)
manually on the candidate revision. Then check that the **Verify release candidate**
job passed on that commit and on its `v*` tag before publishing. That job fails unless
the libtiff comparison passed, and it runs `cargo publish --dry-run`. It does not
publish.
