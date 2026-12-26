#!/bin/sh
# Prints a CycloneDX bill of materials of the Debian packages installed here.
#
# The image build runs it in the finished runtime stage, which has no Python
# or jq, only dpkg. `packaging/docker/smoke.sh` checks that what it wrote is
# JSON and complete.
set -eu

release=$(. /etc/os-release && echo "$ID-$VERSION_ID")

printf '{"bomFormat":"CycloneDX","specVersion":"1.6","version":1,'
printf '"metadata":{"component":{"type":"operating-system","name":"%s"}},"components":[' "$release"
# Names, versions and architectures hold no character that JSON escapes. In a
# package URL, `+` is written %2B.
dpkg-query -W -f '${db:Status-Status} ${Package} ${Version} ${Architecture}\n' \
  | LC_ALL=C sort \
  | awk -v distro="$release" '
      $1 == "installed" {
        version = $3
        name = $2
        gsub(/\+/, "%2B", version)
        gsub(/\+/, "%2B", name)
        purl = "pkg:deb/debian/" name "@" version "?arch=" $4 "&distro=" distro
        printf "%s{\"type\":\"library\",\"bom-ref\":\"%s\",\"name\":\"%s\",\"version\":\"%s\",\"purl\":\"%s\"}", \
          separator, purl, $2, $3, purl
        separator = ","
      }'
printf ']}\n'
