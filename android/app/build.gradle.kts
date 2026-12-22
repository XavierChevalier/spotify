plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

// Processors to build for, as compiled by scripts/build-apk.sh.
val abis = (findProperty("sillon.abis") as String? ?: "arm64-v8a,armeabi-v7a,x86_64").split(",")

// Signing values come from the environment, never from the repository.
val releaseKeystore: String? = System.getenv("SILLON_KEYSTORE")

android {
    namespace = "app.sillon.player"
    compileSdk = 36

    defaultConfig {
        applicationId = "app.sillon.player"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
    }

    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                storeFile = file(releaseKeystore)
                storePassword = System.getenv("SILLON_KEYSTORE_PASSWORD")
                keyAlias = System.getenv("SILLON_KEY_ALIAS")
                keyPassword = System.getenv("SILLON_KEY_PASSWORD")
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

    // One APK per processor: each phone downloads only its own native code.
    splits {
        abi {
            isEnable = true
            reset()
            include(*abis.toTypedArray())
            isUniversalApk = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    lint {
        warningsAsErrors = true
        abortOnError = true
        // Versions are updated deliberately, not because a newer one exists.
        disable += setOf("GradleDependency", "AndroidGradlePluginVersion", "OldTargetApi", "NewerVersionAvailable")
    }
}

kotlin {
    jvmToolchain(21)
    compilerOptions {
        jvmTarget = org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17
        allWarningsAsErrors = true
    }
}
