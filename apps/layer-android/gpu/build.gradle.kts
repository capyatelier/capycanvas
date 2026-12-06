import org.gradle.api.file.DirectoryProperty
import org.gradle.api.tasks.OutputDirectory

plugins {
    id("com.android.application")
}
val capyAbis = providers.gradleProperty("capyAbi").getOrElse("arm64-v8a,x86_64").split(",")
val capyRustProfile = providers.gradleProperty("capyRustProfile")
    .orElse(providers.environmentVariable("CAPY_RUST_PROFILE"))
val capyMinSdk = 31
val capyReleaseIdentity = providers.gradleProperty("capyReleaseIdentity").isPresent

abstract class RustBuild : Exec() {
    @get:OutputDirectory
    abstract val jniDirectory: DirectoryProperty
}

android {
    namespace = "art.capycanvas.gpu"
    compileSdk = 37
    buildToolsVersion = "37.0.0"
    ndkVersion = "29.0.14206865"
    defaultConfig {
        applicationId = providers.gradleProperty("capyApplicationId").getOrElse(if (capyReleaseIdentity) "art.capycanvas" else "art.capycanvas.gpu")
        manifestPlaceholders["capyAppLabel"] = providers.gradleProperty("capyAppLabel").getOrElse("Capy GPU Android")
        minSdk = capyMinSdk
        targetSdk = 37
        versionCode = 1
        versionName = "1.0"
        ndk.abiFilters.addAll(capyAbis)
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

androidComponents.onVariants { variant ->
    val profile = capyRustProfile.getOrElse(if (variant.buildType == "debug") "dev-perf" else "release")
    val rustBuild = tasks.register<RustBuild>("rustBuild${variant.name.replaceFirstChar { it.uppercase() }}") {
        jniDirectory.set(layout.buildDirectory.dir("rustJniLibs/${variant.name}"))
        workingDir = rootDir.resolve("../..")
        environment("ANDROID_NDK_HOME", "${System.getenv("ANDROID_HOME") ?: System.getProperty("user.home") + "/Android/Sdk"}/ndk/29.0.14206865")
        commandLine(listOf("cargo", "ndk") + capyAbis.flatMap { listOf("-t", it) } +
            listOf("--platform", "$capyMinSdk", "-o", jniDirectory.get().asFile.absolutePath,
                "build", "--locked", "--profile", profile, "-p", "layer-android-gpu") +
            (if (capyReleaseIdentity) listOf("--features", "release-identity") else emptyList()))
        inputs.files(fileTree(rootDir.resolve("../../crates")) { include("**/*.rs", "**/*.wgsl", "**/*.pgm", "**/*.png", "**/*.bin", "**/Cargo.toml") })
        inputs.files(fileTree(rootDir.resolve("../../vendor")) { include("**/*.rs", "**/*.wgsl", "**/Cargo.toml") })
        inputs.files(fileTree(rootDir.resolve("../layer-android-gpu")) { include("**/*.rs", "**/Cargo.toml") })
        inputs.files(fileTree(rootDir.resolve("../../assets")))
        inputs.files(rootDir.resolve("../../Cargo.lock"), rootDir.resolve("../../Cargo.toml"), rootDir.resolve("../../.cargo/config.toml"))
        inputs.property("abi", capyAbis)
        inputs.property("profile", profile)
        inputs.property("releaseIdentity", capyReleaseIdentity)
    }
    variant.sources.jniLibs?.addGeneratedSourceDirectory(rustBuild) { it.jniDirectory }
}
