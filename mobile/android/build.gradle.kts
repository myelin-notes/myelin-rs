import java.util.Properties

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

    // Release signing: keystore.properties (storeFile, storePassword, keyAlias, keyPassword; gitignored)
    // or MOBL_KEYSTORE, MOBL_KEYSTORE_PASSWORD, MOBL_KEY_ALIAS, MOBL_KEY_PASSWORD. With neither, the
    // release build is signed with the DEBUG keystore: installable, but NOT for store upload.
    val props = Properties().apply { file("keystore.properties").takeIf { it.exists() }?.reader()?.use(::load) }
    fun setting(key: String, env: String): String? = props.getProperty(key) ?: System.getenv(env)
    val releaseKeystore = setting("storeFile", "MOBL_KEYSTORE")

    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = setting("storePassword", "MOBL_KEYSTORE_PASSWORD")
                keyAlias = setting("keyAlias", "MOBL_KEY_ALIAS")
                keyPassword = setting("keyPassword", "MOBL_KEY_PASSWORD")
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            signingConfig = signingConfigs.findByName("release") ?: signingConfigs.getByName("debug")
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
