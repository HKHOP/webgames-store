plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "com.hkhop.webgamesstore"
    compileSdk = 35

    defaultConfig {
        applicationId = "com.hkhop.webgamesstore"
        minSdk = 28
        targetSdk = 35
        versionCode = 124
        versionName = "0.1.24"
    }

    signingConfigs {
        create("release") {
            storeFile = rootProject.file("../android-signing/webgames-store.jks")
            storePassword = "webgames-store"
            keyAlias = "webgames"
            keyPassword = "webgames-store"
        }
    }

    buildTypes {
        getByName("release") {
            isMinifyEnabled = false
            signingConfig = signingConfigs.getByName("release")
        }
        getByName("debug") {
            signingConfig = signingConfigs.getByName("release")
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }
}

// The shared UI (../ui) is the app's asset folder.
val syncUi = tasks.register<Sync>("syncUi") {
    from(rootProject.file("../ui"))
    into(layout.projectDirectory.dir("src/main/assets/ui"))
}

tasks.named("preBuild") {
    dependsOn(syncUi)
}
