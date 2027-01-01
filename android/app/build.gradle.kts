plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "id.titip.app"
    compileSdk { version = release(37) { minorApiLevel = 2 } }
    buildToolsVersion = "37.0.0"

    defaultConfig {
        applicationId = "id.titip.app"
        minSdk = 33 // first version with X25519
        targetSdk = 37
        versionCode = 503
        versionName = "0.5.3"
    }
    buildFeatures { compose = true; buildConfig = true }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"), "proguard-rules.pro")
            // Installed by hand on our own phones, so this computer's debug key is enough.
            signingConfig = signingConfigs.getByName("debug")
        }
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2026.12.00"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("com.squareup.okhttp3:okhttp:5.5.1")
    implementation("com.google.android.gms:play-services-code-scanner:16.1.0")
    constraints {
        // The scanner asks for a version that is too old for the file picker.
        implementation("androidx.fragment:fragment:1.9.2")
    }
    testImplementation("junit:junit:4.13.2")
    testImplementation("org.json:json:20261213")
}
