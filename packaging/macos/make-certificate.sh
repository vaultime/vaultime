#!/usr/bin/env bash
# SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
# SPDX-License-Identifier: GPL-3.0-or-later

# Makes the certificate that signs Vaultime for macOS. Apple signs only the
# apps of its paid program, so it is one of Vaultime's own, which signs every
# version alike. A release takes it from the secrets MACOS_CERTIFICATE_BASE64
# and MACOS_CERTIFICATE_PASSWORD, and check-signer.sh beside this script
# holds it to the digest in release-certificate-sha256.txt. A manual run of
# the release without the secrets makes a throwaway one here the same way.
#
#   make-certificate.sh <new folder>
#
# The folder must not exist yet. It gets:
#   vaultime-macos.p12         the certificate with its key, the file to keep
#   vaultime-macos.password    the password of that file, to keep with it
#   vaultime-macos.p12.base64  the file in base64, as the secret takes it
#   certificate-sha256.txt     the digest of the certificate, to pin
# Takes OPENSSL, else the openssl on the PATH, which has to be OpenSSL 3, as
# Git for Windows and Homebrew bring it.
set -euo pipefail

# Longer than Vaultime will ship, as macOS takes an app signed by a new
# certificate for another app.
validity_days=36500
key_bits=4096
name=Vaultime

folder=${1:?usage: make-certificate.sh <new folder>}
openssl=${OPENSSL:-openssl}
version=$("$openssl" version)
if [[ $version != "OpenSSL 3"* ]]; then
  echo "This needs OpenSSL 3, and $openssl is $version." >&2
  exit 1
fi

umask 077
mkdir "$folder"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# Read by openssl from its environment, never from its arguments.
VAULTIME_CERTIFICATE_PASSWORD=$("$openssl" rand -hex 32)
export VAULTIME_CERTIFICATE_PASSWORD

# A file rather than -subj, which Git Bash would take for a path.
cat >"$work/certificate.cnf" <<EOF
[req]
distinguished_name = subject
prompt = no
x509_extensions = signing

[subject]
CN = $name

[signing]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
subjectKeyIdentifier = hash
EOF

# The key reaches the disk only encrypted.
"$openssl" genpkey -algorithm RSA -pkeyopt "rsa_keygen_bits:$key_bits" -aes-256-cbc \
  -pass env:VAULTIME_CERTIFICATE_PASSWORD -out "$work/key.pem" 2>/dev/null
"$openssl" req -new -x509 -config "$work/certificate.cnf" -key "$work/key.pem" \
  -passin env:VAULTIME_CERTIFICATE_PASSWORD -sha256 -days "$validity_days" -out "$work/certificate.pem"
"$openssl" pkcs12 -export -name "$name" -inkey "$work/key.pem" -in "$work/certificate.pem" \
  -passin env:VAULTIME_CERTIFICATE_PASSWORD -passout env:VAULTIME_CERTIFICATE_PASSWORD \
  -out "$folder/vaultime-macos.p12"
printf '%s' "$VAULTIME_CERTIFICATE_PASSWORD" >"$folder/vaultime-macos.password"
"$openssl" base64 -A -in "$folder/vaultime-macos.p12" -out "$folder/vaultime-macos.p12.base64"

# The SHA-256 digest of the certificate as DER, as codesign hands it out.
digest=$("$openssl" x509 -in "$work/certificate.pem" -noout -fingerprint -sha256 |
  sed -e 's/^[^=]*=//' | tr -d ':\r' | tr 'A-F' 'a-f')
if ! [[ $digest =~ ^[0-9a-f]{64}$ ]]; then
  echo "Could not read the digest of the certificate." >&2
  exit 1
fi
printf '%s\n' "$digest" >"$folder/certificate-sha256.txt"
echo "Made the certificate $name in $folder, valid until $("$openssl" x509 -in "$work/certificate.pem" -noout -enddate | sed -e 's/^notAfter=//')."
echo "Its SHA-256 digest, to pin: $digest"
