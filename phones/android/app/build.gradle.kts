plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "dev.marielise.rustysonus"
    compileSdk = 36
    ndkVersion = "28.2.13676358"
    defaultConfig {
        applicationId = "dev.marielise.rustysonus"
        minSdk = 28
        targetSdk = 36
        versionCode = 1
        versionName = "0.1.0"
        ndk { abiFilters += "arm64-v8a" }
    }
    buildTypes {
        release {
            isMinifyEnabled = true
            isShrinkResources = true
            proguardFiles(getDefaultProguardFile("proguard-android-optimize.txt"))
        }
    }
    buildFeatures { compose = true }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    sourceSets["main"].jniLibs.srcDir(layout.buildDirectory.dir("rust"))
}

kotlin { compilerOptions { jvmTarget.set(org.jetbrains.kotlin.gradle.dsl.JvmTarget.JVM_17) } }

val rust by tasks.registering(Exec::class) {
    workingDir = file("../../..")
    environment("ANDROID_NDK_HOME", android.ndkDirectory.path)
    environment("CARGO_TARGET_DIR", file("../../../target/phones").path)
    // Android Studio starts without the shell's PATH.
    val tools = System.getProperty("user.home") + "/.cargo/bin"
    environment("PATH", "$tools:/opt/homebrew/bin:" + System.getenv("PATH"))
    commandLine("$tools/cargo", "ndk", "-t", "arm64-v8a", "-P", "28", "-o", layout.buildDirectory.dir("rust").get().asFile.path, "build", "--release", "--locked", "-p", "rustysonus-phone")
}
tasks.named("preBuild") { dependsOn(rust) }

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.10.01"))
    implementation("androidx.compose.material3:material3")
    implementation("androidx.activity:activity-compose:1.10.1")
}
