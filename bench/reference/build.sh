#!/bin/sh
# Fetches SonoBus's AOO engine at a fixed commit and builds the comparison harness.
set -e
cd "$(dirname "$0")"
COMMIT=35f1062dab196b9838a4bb529c4bf6592b7f5987
mkdir -p build && cd build
if [ ! -d sonobus/deps/aoo ]; then
    git clone -q --filter=blob:none --no-checkout https://github.com/sonosaurus/sonobus.git
    git -C sonobus sparse-checkout set deps/aoo
    git -C sonobus checkout -q $COMMIT
fi
A=sonobus/deps/aoo
OPUS=${OPUS_PREFIX:-$(brew --prefix opus)}
c++ -std=c++17 -O2 -w -DUSE_CODEC_OPUS=1 -DAOO_STATIC -DLOGLEVEL=0 \
    -I$A/lib -I$A/deps -I$OPUS/include ../harness.cpp \
    $A/lib/src/source.cpp $A/lib/src/sink.cpp $A/lib/src/common.cpp $A/lib/src/sync.cpp $A/lib/src/time.cpp \
    $A/lib/src/codec_opus.cpp $A/lib/src/codec_pcm.cpp \
    $A/deps/oscpack/osc/OscTypes.cpp $A/deps/oscpack/osc/OscOutboundPacketStream.cpp $A/deps/oscpack/osc/OscReceivedElements.cpp \
    $OPUS/lib/libopus.a -o harness
