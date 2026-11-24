// The app module is the root project. libclient.so is placed in src/main/jniLibs by
// scripts/build-android.sh.
plugins {
    id("com.android.application") version "9.5.2"
    id("com.android.library") version "9.5.2" apply false
}

android {
    namespace = "com.github.wintersteve25.myelinrs"
    compileSdk = 36
    // The NDK scripts/build-android.sh links with; AGP strips libclient.so with it.
    ndkVersion = "26.3.11579264"

    defaultConfig {
        applicationId = "com.github.wintersteve25.myelinrs"
        minSdk = 24
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        ndk {
            abiFilters += listOf("arm64-v8a", "armeabi-v7a", "x86_64")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation(project(":mobl"))
}
