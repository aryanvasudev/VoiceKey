#!/usr/bin/env bash
# VoiceKey Android .aar Packaging Script
# Packages VoiceKey native libraries (.so), UniFFI bindings, and Android manifest
# into a production-ready Android Archive (.aar).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
ANDROID_DIR="${PROJECT_ROOT}/android/voicekey-core"
JNI_LIBS_DIR="${ANDROID_DIR}/src/main/jniLibs"
JAVA_SRC_DIR="${ANDROID_DIR}/src/main/java"
OUTPUT_DIR="${ANDROID_DIR}/build/outputs/aar"
TARGET_AAR="${PROJECT_ROOT}/target/voicekey-core.aar"

echo "=========================================================="
echo " VoiceKey Android AAR Packager                            "
echo "=========================================================="

mkdir -p "${OUTPUT_DIR}"
mkdir -p "${PROJECT_ROOT}/target"

# Auto-detect JDK 17 / Android SDK if not already set in environment
if [[ -z "${JAVA_HOME:-}" ]]; then
    for candidate in /usr/lib/jvm/java-17-openjdk-amd64 /usr/lib/jvm/temurin-17-jdk-amd64; do
        if [[ -d "${candidate}" ]]; then
            export JAVA_HOME="${candidate}"
            export PATH="${JAVA_HOME}/bin:${PATH}"
            break
        fi
    done
fi

if [[ -z "${ANDROID_HOME:-}" && -d "${HOME}/Android/Sdk" ]]; then
    export ANDROID_HOME="${HOME}/Android/Sdk"
fi

# Build AAR via Gradle wrapper
if [[ ! -f "${PROJECT_ROOT}/android/gradlew" ]]; then
    echo "ERROR: Gradle wrapper (${PROJECT_ROOT}/android/gradlew) not found!" >&2
    exit 1
fi

echo "==> Building AAR via Gradle wrapper..."
(cd "${PROJECT_ROOT}/android" && ./gradlew :voicekey-core:assembleRelease)
if [[ -f "${OUTPUT_DIR}/voicekey-core-release.aar" ]]; then
    cp "${OUTPUT_DIR}/voicekey-core-release.aar" "${TARGET_AAR}"
    echo "==> AAR built successfully via Gradle: ${TARGET_AAR}"
    exit 0
elif [[ -f "${OUTPUT_DIR}/voicekey-core.aar" ]]; then
    cp "${OUTPUT_DIR}/voicekey-core.aar" "${TARGET_AAR}"
    echo "==> AAR built successfully via Gradle: ${TARGET_AAR}"
    exit 0
else
    echo "ERROR: Gradle finished but no AAR found in ${OUTPUT_DIR}" >&2
    exit 1
fi
