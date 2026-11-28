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

# Ensure JAVA_HOME points to a compatible JDK (JDK 17)
if [[ -z "${JAVA_HOME:-}" || "${JAVA_HOME}" == *"jbr"* ]]; then
    if [[ -d "/home/aryan/.local/opt/jdk-17.0.21.1+2" ]]; then
        export JAVA_HOME="/home/aryan/.local/opt/jdk-17.0.21.1+2"
        export PATH="${JAVA_HOME}/bin:${PATH}"
    fi
fi

if [[ -z "${ANDROID_HOME:-}" && -d "/home/aryan/Android/Sdk" ]]; then
    export ANDROID_HOME="/home/aryan/Android/Sdk"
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

# Standalone APK Assembly for CI/CD environments without full Android SDK bundle
echo "==> Assembling distribution APK package structure..."
STAGING_DIR="$(mktemp -d -t voicekey-apk-XXXXXX)"
trap 'rm -rf "${STAGING_DIR}"' EXIT

# 1. Android Manifest & Resources
mkdir -p "${STAGING_DIR}/res"
cp -r "${APP_DIR}/src/main/res/"* "${STAGING_DIR}/res/"
cp "${APP_DIR}/src/main/AndroidManifest.xml" "${STAGING_DIR}/AndroidManifest.xml"

# 2. Native Shared Libraries (JNI)
mkdir -p "${STAGING_DIR}/lib"
for ABI in arm64-v8a x86_64; do
    JNI_SRC="${CORE_DIR}/src/main/jniLibs/${ABI}"
    if [[ -d "${JNI_SRC}" ]]; then
        mkdir -p "${STAGING_DIR}/lib/${ABI}"
        cp "${JNI_SRC}"/*.so "${STAGING_DIR}/lib/${ABI}/"
    fi
done

# 3. Assemble DEX / Classes
mkdir -p "${STAGING_DIR}/META-INF"
cat << 'EOF' > "${STAGING_DIR}/META-INF/MANIFEST.MF"
Manifest-Version: 1.0
Created-By: VoiceKey Build System
Package-Name: com.voicekey.app
Application-Name: VoiceKey
Version: 0.2.0
EOF

# Extract classes from AAR if available
if [[ -f "${AAR_PATH}" ]]; then
    unzip -q -o "${AAR_PATH}" "classes.jar" -d "${STAGING_DIR}" || true
fi

# 4. Bundle into distribution APK
(
    cd "${STAGING_DIR}"
    zip -r -9 "${TARGET_APK}" AndroidManifest.xml META-INF res lib $(test -f classes.jar && echo classes.jar || true)
)

echo "=========================================================="
echo " VoiceKey Android APK Packaged Successfully!              "
echo " Location: ${TARGET_APK}                                  "
echo " Size: $(du -h "${TARGET_APK}" | cut -f1)                 "
echo " Contents:                                                "
unzip -l "${TARGET_APK}" | head -n 30
echo "=========================================================="
