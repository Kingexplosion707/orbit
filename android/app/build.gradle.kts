plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "ca.orbit.link"
    compileSdk = 35
    defaultConfig {
        applicationId = "ca.orbit.link"
        minSdk = 29
        targetSdk = 35
        versionCode = 1
        versionName = "0.1"
        ndk { abiFilters += listOf("arm64-v8a", "armeabi-v7a") }
    }
    signingConfigs {
        create("own") {
            // Kept outside the repo. The same key is needed for every update.
            storeFile = file(System.getenv("ORBIT_KEYSTORE") ?: "orbit.jks")
            storePassword = System.getenv("ORBIT_KEYPASS")
            keyAlias = "orbit"
            keyPassword = System.getenv("ORBIT_KEYPASS")
        }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "rules.pro")
            signingConfig = signingConfigs.getByName("own")
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions { jvmTarget = "17" }
    lint { checkReleaseBuilds = false }
}

dependencies {
    implementation("com.google.zxing:core:3.5.3")
}
