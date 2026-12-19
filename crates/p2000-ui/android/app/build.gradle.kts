plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("com.google.gms.google-services")
}

android {
    namespace = "nl.barfu.p2000"
    compileSdk = 34
    buildToolsVersion = "34.0.0"

    defaultConfig {
        applicationId = "nl.barfu.p2000"
        minSdk = 24
        // targetSdk 32: bij een pure NativeActivity (geen Kotlin-Activity) kunnen we POST_NOTIFICATIONS niet
        // zelf runtime-aanvragen; op targetSdk ≤32 toont Android de notificatie-prompt automatisch zodra het
        // kanaal wordt aangemaakt (App.onCreate). Zo werkt push bij een verse installatie zonder extra UI.
        targetSdk = 32
        versionCode = 1
        versionName = "0.1"
        ndk { abiFilters += "arm64-v8a" }
    }

    buildTypes {
        release { isMinifyEnabled = false }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    // De egui-.so bouwen we zelf met cargo-ndk (scripts/build-android.sh) en zetten we hier neer:
    sourceSets["main"].jniLibs.srcDirs("src/main/jniLibs")
}

dependencies {
    implementation(platform("com.google.firebase:firebase-bom:33.5.1"))
    implementation("com.google.firebase:firebase-messaging")
}
