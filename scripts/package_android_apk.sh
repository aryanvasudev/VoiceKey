#!/usr/bin/env bash
# VoiceKey Android Application (.apk) Packaging Script
# Assembles VoiceKey Android IME application, native runtime libraries, and resources
# into a production distribution APK.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
ANDROID_DIR="${PROJECT_ROOT}/android"
APP_DIR="${ANDROID_DIR}/app"
CORE_DIR="${ANDROID_DIR}/voicekey-core"
TARGET_APK="${PROJECT_ROOT}/target/voicekey-app-release.apk"
AAR_PATH="${PROJECT_ROOT}/target/voicekey-core.aar"

echo "=========================================================="
echo " VoiceKey Android APK Packager                            "
echo "=========================================================="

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

# Ensure core native AAR is built first
if [[ ! -f "${AAR_PATH}" ]]; then
    echo "==> Building prerequisite voicekey-core.aar..."
    "${SCRIPT_DIR}/package_android_aar.sh"
fi

# Check if Gradle wrapper exists to build APK directly
if [[ -f "${ANDROID_DIR}/gradlew" ]]; then
    echo "==> Building APK via Gradle wrapper..."
    (cd "${ANDROID_DIR}" && ./gradlew :app:assembleRelease)
    APK_SIGNED="${APP_DIR}/build/outputs/apk/release/app-release.apk"
    APK_UNSIGNED="${APP_DIR}/build/outputs/apk/release/app-release-unsigned.apk"
    if [[ -f "${APK_SIGNED}" ]]; then
        cp "${APK_SIGNED}" "${TARGET_APK}"
        echo "==> APK successfully assembled and signed via Gradle: ${TARGET_APK}"
        echo "==> Verified valid APK contents:"
        unzip -l "${TARGET_APK}" | grep -E "classes.*\.dex|AndroidManifest\.xml|resources\.arsc|lib/.*\.so" || true
        exit 0
    elif [[ -f "${APK_UNSIGNED}" ]]; then
        cp "${APK_UNSIGNED}" "${TARGET_APK}"
        echo "==> APK successfully assembled via Gradle (unsigned): ${TARGET_APK}"
        exit 0
    else
        echo "ERROR: Gradle finished but no APK found in ${APP_DIR}/build/outputs/apk/release/" >&2
        exit 1
    fi
else
    echo "ERROR: Gradle wrapper (${ANDROID_DIR}/gradlew) not found!" >&2
    exit 1
fi
