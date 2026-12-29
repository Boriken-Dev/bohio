#!/bin/bash
# Starts real VNC servers for tests/live.rs, on this machine only, until "stop".
#
#   live.sh start DIR   needs Xvnc, vncpasswd, openssl, python3 and qemu-system-x86_64; DIR takes keys and logs
#   live.sh stop DIR
#
# XVNC and VNCPASSWD name the programs where they are not in the PATH.
#
#   5921 Xvnc, VNC password      5922 Xvnc, RSA-AES 256       5923 Xvnc, X.509 and a password
#   5924 Xvnc, X.509 alone       5925 Xvnc, RSA-AES 128       5926 Xvnc, RSA-AES 256 for the login only
#   5930 QEMU, no password, a tone of 1000 Hz
#   5931 QEMU, X.509 and a password
#
# The password is "try-this".
set -u
here=$(cd "$(dirname "$0")" && pwd)
command=$1
dir=$2
xvnc=${XVNC:-Xvnc}
vncpasswd=${VNCPASSWD:-vncpasswd}

if [ "$command" = stop ]; then
  [ -f "$dir/pids" ] && xargs kill < "$dir/pids"
  rm -f "$dir/pids"
  exit 0
fi

mkdir -p "$dir/tls"
: > "$dir/pids"
printf 'try-this' | "$vncpasswd" -f > "$dir/passwd"
chmod 600 "$dir/passwd"
if [ ! -s "$dir/tls/server-key.pem" ]; then
  # An authority, and a server's certificate it has signed.
  new() { openssl req -newkey rsa:2048 -nodes -keyout "$dir/tls/$1-key.pem" -subj "/CN=$2" "${@:3}" 2> /dev/null; }
  new ca vnc-try-authority -x509 -days 30 -addext keyUsage=critical,keyCertSign -out "$dir/tls/ca-cert.pem"
  new server localhost | openssl x509 -req -days 30 -CA "$dir/tls/ca-cert.pem" -CAkey "$dir/tls/ca-key.pem" \
    -extfile <(printf 'subjectAltName=DNS:localhost\nbasicConstraints=critical,CA:FALSE') \
    -out "$dir/tls/server-cert.pem" 2> /dev/null
  openssl genrsa -traditional -out "$dir/rsa.pem" 2048 2> /dev/null
fi

run() {
  name=$1
  shift
  setsid nohup "$@" > "$dir/$name.log" 2>&1 < /dev/null &
  echo $! >> "$dir/pids"
}

desk() {
  run "xvnc$1" "$xvnc" ":$1" -rfbport "59$1" -localhost -geometry 640x400 -depth 24 -rfbauth "$dir/passwd" \
    -RSAKey "$dir/rsa.pem" -X509Cert "$dir/tls/server-cert.pem" -X509Key "$dir/tls/server-key.pem" \
    -BlacklistThreshold=1000 -SecurityTypes "$2"
}

# A boot sector that hides the blinking cursor, lets the PC's speaker sound at 1193182 / 1193 Hz and sleeps.
"${PYTHON:-python3}" - "$dir/tone.img" << 'END'
import sys

code = bytes.fromhex("b401b90020cd10b0b6e643b8a904e64288e0e642e4610c03e661f4ebfd")
with open(sys.argv[1], "wb") as image:
    image.write(code.ljust(510, b"\0") + b"\x55\xaa")
END

machine() {
  run "qemu$1" qemu-system-x86_64 -display none -m 64 -audiodev none,id=sound -machine pc,pcspk-audiodev=sound \
    -drive "file=$dir/tone.img,format=raw,if=floppy,readonly=on" -boot a "${@:3}" -vnc "127.0.0.1:$1,audiodev=sound$2"
}

desk 21 VncAuth
desk 22 RA2_256
desk 23 X509Vnc
desk 24 X509None
desk 25 RA2
desk 26 RA2ne_256
machine 30 ,power-control=on
machine 31 ,password-secret=word,tls-creds=tls -object secret,id=word,data=try-this \
  -object "tls-creds-x509,id=tls,dir=$dir/tls,endpoint=server,verify-peer=no"
sleep 3
for number in 21 22 23 24 25 26; do
  run "scene$number" "${PYTHON:-python3}" "$here/x11_scene.py" "$number"
done
sleep 3
