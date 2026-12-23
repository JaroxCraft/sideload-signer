#!/bin/bash
# Signs the same apps with the same certificate and profiles, with Sideload Signer and with zsign.
# The times are of whole programs: from the IPA on disk to the signed IPA on disk.
set -euo pipefail
cd /work
TEAM=BENCHMARK1
RUNS=${RUNS:-10}

fetch() { [ -s "$1.ipa" ] || { curl -fsSL "$2" -o "$1.part" && mv "$1.part" "$1.ipa"; }; }
fetch feather https://github.com/claration/feather/releases/download/v2.10.1/Feather.ipa
fetch delta https://github.com/rileytestut/Delta/releases/download/v1.6/Delta_1_6.ipa
fetch utm-se https://github.com/utmapp/UTM/releases/download/v5.0.9-2/UTM-SE.ipa
fetch provenance https://github.com/Provenance-Emu/Provenance/releases/download/3.3.0/Provenance-3.3.0-iOS.ipa

# A made-up authority with the name of Apple's, because zsign picks the certificate chain by that name.
if [ ! -s key.p12 ]; then
    openssl req -x509 -newkey rsa:2048 -nodes -days 3650 -keyout ca.key -out ca.pem 2>/dev/null \
        -subj "/CN=Apple Worldwide Developer Relations Certification Authority/OU=G3/O=Apple Inc./C=US"
    openssl req -newkey rsa:2048 -nodes -keyout key.pem -out key.csr 2>/dev/null \
        -subj "/UID=$TEAM/CN=Apple Distribution: Benchmark ($TEAM)/OU=$TEAM/O=Benchmark/C=US"
    openssl x509 -req -in key.csr -CA ca.pem -CAkey ca.key -CAcreateserial -days 3650 -out cert.pem 2>/dev/null
    openssl pkcs12 -export -inkey key.pem -in cert.pem -certfile ca.pem -out key.p12 -passout pass:benchmark
fi

profile() {
    cat > profile.plist <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>Name</key><string>Benchmark</string>
<key>TeamIdentifier</key><array><string>$TEAM</string></array>
<key>ExpirationDate</key><date>2035-01-01T00:00:00Z</date>
<key>DeveloperCertificates</key><array><data>$(openssl x509 -in cert.pem -outform der | base64 -w0)</data></array>
<key>Entitlements</key><dict>
<key>application-identifier</key><string>$TEAM.$1</string>
<key>com.apple.developer.team-identifier</key><string>$TEAM</string>
<key>aps-environment</key><string>production</string>
<key>get-task-allow</key><false/>
</dict></dict></plist>
PLIST
    openssl cms -sign -binary -nodetach -in profile.plist -signer cert.pem -inkey key.pem -outform der -out "$2"
}

rm -rf out results
mkdir out results
for app in ${APPS:-feather delta utm-se provenance}; do
    rm -f "$app"-*.mobileprovision
    ours=() theirs=() number=0
    for id in $(sideload-sign ids "$app.ipa"); do
        file="$app-$((number++)).mobileprovision"
        profile "$id" "$file"
        ours+=("$file") theirs+=(-m "$file")
    done
    # -f: no cache of an earlier run. -W: Sideload Signer leaves out Apple Watch apps as well.
    zsign="zsign -q -f -W -k key.p12 -p benchmark ${theirs[*]} -t /work/out"
    sign="sideload-sign key.p12 benchmark"
    hyperfine --warmup 1 --runs "$RUNS" --export-json "results/$app.json" \
        -n sideload-signer "$sign 6 $app.ipa out/ours.ipa ${ours[*]}" \
        -n zsign "$zsign -z 6 -o out/zsign.ipa $app.ipa" \
        -n zsign-uncompressed "$zsign -z 0 -o out/zsign-0.ipa $app.ipa"
    stat -c '%n %s' "$app.ipa" out/*.ipa | tee "results/$app.sizes"
    for ipa in out/ours.ipa out/zsign.ipa; do unzip -tqq "$ipa"; done
    rm -rf out/*
done
echo; echo "Median in seconds"
for file in results/*.json; do
    jq -r --arg app "$(basename "$file" .json)" '"\($app): " + ([.results[] | "\(.command) \(.median * 1000 | round / 1000)"] | join(", "))' "$file"
done
