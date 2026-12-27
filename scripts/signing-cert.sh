#!/bin/zsh
# Makes a self-signed certificate, "Titip Signing", in your login keychain. Only codesign may use its key.
# It is not trusted for anything. To undo this, delete it in Keychain Access.
set -eu
name="Titip Signing"; keychain=login.keychain-db
security find-certificate -c $name $keychain >/dev/null 2>&1 && { echo "It exists already"; exit 0; }
umask 077; d=$(mktemp -d); trap 'rm -rf "${d:?}"' EXIT
cat > $d/c.cnf <<C
[req]
distinguished_name = dn
x509_extensions = ext
prompt = no
[dn]
CN = $name
[ext]
basicConstraints = critical, CA:FALSE
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
C
/usr/bin/openssl req -x509 -newkey rsa:2048 -nodes -sha256 -days 7300 -config $d/c.cnf -keyout $d/k.pem -out $d/c.pem 2>/dev/null
pass=$(/usr/bin/openssl rand -hex 16)
/usr/bin/openssl pkcs12 -export -inkey $d/k.pem -in $d/c.pem -name $name -out $d/c.p12 -passout pass:$pass
security import $d/c.p12 -k $keychain -P $pass -T /usr/bin/codesign >/dev/null
echo "Made the certificate “$name” in your login keychain"
