plugins {
    id("com.android.library")
}

android {
    namespace = "com.github.wintersteve25.mobl"
    compileSdk = 36

    defaultConfig {
        minSdk = 24
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    implementation("androidx.activity:activity:1.13.0")
    implementation("androidx.documentfile:documentfile:1.0.1")
    implementation("com.google.mlkit:digital-ink-recognition:19.0.0")
    implementation("com.android.billingclient:billing:9.1.0")
}
