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
val capyBench = providers.gradleProperty("capyBench").isPresent
check(!(capyBench && capyReleaseIdentity)) { "A bench build cannot use the release identity" }
val capyApplicationId = providers.gradleProperty("capyApplicationId")
val capyUploadKeystore = providers.environmentVariable("CAPY_UPLOAD_KEYSTORE")
check(!(capyBench && capyApplicationId.isPresent)) { "A bench build is always art.capycanvas.bench; drop capyApplicationId" }
check(!(capyBench && capyUploadKeystore.isPresent)) { "A bench build is signed with the debug key; unset CAPY_UPLOAD_KEYSTORE" }
val capyVersion = Regex("^version = \"(\\d+)\\.(\\d+)\\.(\\d+)\"$", RegexOption.MULTILINE)
    .find(providers.fileContents(rootProject.layout.projectDirectory.file("../../Cargo.toml")).asText.get())!!
    .groupValues.drop(1).map(String::toInt)
check(capyVersion[0] in 1..209 && capyVersion[1] in 0..99 && capyVersion[2] in 0..99) {
    "Version ${capyVersion.joinToString(".")} exceeds build-number bounds"
}
val capyDefaultVersionCode = capyVersion[0] * 10_000_000 + capyVersion[1] * 100_000 + capyVersion[2] * 1_000 + 990
val capyVersionCode = providers.gradleProperty("capyVersionCode").map(String::toInt).getOrElse(capyDefaultVersionCode)
val capyVersionName = providers.gradleProperty("capyVersionName").getOrElse(capyVersion.joinToString("."))
val capyBetaVersion = providers.environmentVariable("CAPY_BETA_VERSION").getOrElse("")
val capyPublicRelease = providers.environmentVariable("CAPY_PUBLIC_RELEASE").getOrElse("")
val capyLastJetpackVersionCode = 1_001_003
val capyLaunchers = listOf("zen-looking-up", "zen-facing-forward", "zen-bathing", "zen-sleeping")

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
        applicationId = capyApplicationId.getOrElse(if (capyReleaseIdentity) "art.capycanvas" else if (capyBench) "art.capycanvas.bench" else "art.capycanvas.gpu")
        manifestPlaceholders["capyAppLabel"] = providers.gradleProperty("capyAppLabel").getOrElse(if (capyReleaseIdentity) "@string/capy_app_name" else if (capyBench) "Capy Bench" else "Capy GPU Android")
        buildConfigField("boolean", "CAPY_BENCH", capyBench.toString())
        minSdk = capyMinSdk
        targetSdk = 37
        versionCode = capyVersionCode
        versionName = capyVersionName
        ndk.abiFilters.addAll(capyAbis)
    }
    buildTypes {
        getByName("release") {
            applicationIdSuffix = ".editor".takeIf { capyReleaseIdentity && !capyApplicationId.isPresent }
            ndk.debugSymbolLevel = "FULL"
            if (capyBench) signingConfig = signingConfigs.getByName("debug")
            capyUploadKeystore.orNull?.let { keystore ->
                signingConfig = signingConfigs.create("upload") {
                    storeFile = file(keystore)
                    storePassword = providers.environmentVariable("CAPY_UPLOAD_KEYSTORE_PASSWORD").get()
                    keyAlias = "upload"
                    keyPassword = storePassword
                }
            }
        }
    }
    sourceSets["main"].res.srcDir(layout.buildDirectory.dir("generated/capy/res").get().asFile)
    sourceSets["main"].res.srcDir(layout.buildDirectory.dir("generated/capy/appNames").get().asFile)
    sourceSets["main"].assets.srcDir(layout.buildDirectory.dir("generated/capy/assets").get().asFile)
    androidResources {
        noCompress += listOf("woff2")
    }
    buildFeatures {
        buildConfig = true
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
        environment("CAPY_BETA_VERSION", capyBetaVersion)
        environment("CAPY_PUBLIC_RELEASE", capyPublicRelease)
        commandLine(listOf("cargo", "ndk") + capyAbis.flatMap { listOf("-t", it) } +
            listOf("--platform", "$capyMinSdk", "-o", jniDirectory.get().asFile.absolutePath,
                "build", "--locked", "--profile", profile, "-p", "layer-android-gpu") +
            (if (capyReleaseIdentity) listOf("--features", "release-identity") else emptyList()) +
            (if (capyBench) listOf("--features", "bench") else emptyList()))
        inputs.files(fileTree(rootDir.resolve("../../crates")) { include("**/*.rs", "**/*.wgsl", "**/*.pgm", "**/*.png", "**/*.bin", "**/Cargo.toml") })
        inputs.files(fileTree(rootDir.resolve("../../vendor")) { include("**/*.rs", "**/*.wgsl", "**/Cargo.toml") })
        inputs.files(fileTree(rootDir.resolve("../layer-android-gpu")) { include("**/*.rs", "**/Cargo.toml") })
        inputs.files(fileTree(rootDir.resolve("../../assets")))
        inputs.files(rootDir.resolve("../../Cargo.lock"), rootDir.resolve("../../Cargo.toml"), rootDir.resolve("../../.cargo/config.toml"))
        inputs.property("abi", capyAbis)
        inputs.property("profile", profile)
        inputs.property("releaseIdentity", capyReleaseIdentity)
        inputs.property("bench", capyBench)
        inputs.property("betaVersion", capyBetaVersion)
        inputs.property("publicRelease", capyPublicRelease)
    }
    variant.sources.jniLibs?.addGeneratedSourceDirectory(rustBuild) { it.jniDirectory }
}

val checkReleaseVersionCode by tasks.registering {
    val code = capyVersionCode
    val floor = capyLastJetpackVersionCode
    val release = capyReleaseIdentity
    doLast { check(!release || code > floor) { "Release versionCode $code must exceed the last Jetpack release's $floor" } }
}
tasks.matching { it.name == "preReleaseBuild" }.configureEach { dependsOn(checkReleaseVersionCode) }

val generateAppNames by tasks.registering(Exec::class) {
    val script = rootDir.resolve("../../tools/build/app_names.py")
    val output = layout.buildDirectory.dir("generated/capy/appNames").get().asFile
    inputs.file(script)
    inputs.file(rootDir.resolve("../../crates/layer-ui/src/localization_languages.rs"))
    inputs.files(fileTree(rootDir.resolve("../../assets/locales")) { include("*/common.ftl") })
    outputs.dir(output)
    commandLine("python3", script, "android", output)
}
tasks.named("preBuild") { dependsOn(generateAppNames) }

val generateLaunchers by tasks.registering {
    val icons = rootDir.resolve("../../assets/icons")
    val output = layout.buildDirectory.dir("generated/capy/res").get().asFile
    val launchers = capyLaunchers
    inputs.files(launchers.map { icons.resolve("layer-$it-symbolic.svg") })
    outputs.dir(output)
    doLast {
        output.deleteRecursively()
        for (directory in listOf("drawable", "mipmap-anydpi", "mipmap-anydpi-v33")) output.resolve(directory).mkdirs()
        for (icon in launchers) {
            val svg = icons.resolve("layer-$icon-symbolic.svg").readText()
            val pose = Regex("""<path[^>]*\sd="([^"]+)"""").find(svg)?.groupValues?.get(1) ?: error("Missing shared $icon path")
            val box = Regex("""viewBox="([^"]+)"""").find(svg)!!.groupValues[1].split(" ").map(String::toFloat)
            val name = icon.replace('-', '_')
            val scale = (216f * 440f / 512f) / maxOf(box[2], box[3])
            val x = (324 - box[2] * scale) / 2 - box[0] * scale
            val y = (324 - box[3] * scale) / 2 - box[1] * scale
            output.resolve("drawable/capy_mark_$name.xml").writeText("""
                <vector xmlns:android="http://schemas.android.com/apk/res/android" android:width="108dp" android:height="108dp" android:viewportWidth="324" android:viewportHeight="324">
                  <group android:translateX="$x" android:translateY="$y" android:scaleX="$scale" android:scaleY="$scale">
                    <path android:fillColor="#f6f5f4" android:fillType="evenOdd" android:pathData="$pose" />
                  </group>
                </vector>
            """.trimIndent())
            for ((directory, monochrome) in listOf("mipmap-anydpi" to "", "mipmap-anydpi-v33" to """<monochrome android:drawable="@drawable/capy_mark_$name" />"""))
                output.resolve("$directory/capy_launcher_$name.xml").writeText("""
                    <adaptive-icon xmlns:android="http://schemas.android.com/apk/res/android">
                      <background android:drawable="@color/capy_brand_background" />
                      <foreground android:drawable="@drawable/capy_mark_$name" />
                      $monochrome
                    </adaptive-icon>
                """.trimIndent())
        }
    }
}
tasks.named("preBuild") { dependsOn(generateLaunchers) }

val generateRustNotices by tasks.registering(Exec::class) {
    val script = rootDir.resolve("../layer-android-gpu/package-notices.mjs")
    val packagedOut = layout.buildDirectory.dir("generated/capy/packaged").get().asFile
    workingDir = rootDir.resolve("../..")
    commandLine(listOf("node", script.absolutePath, rootDir.resolve("../layer-android-gpu/Cargo.toml").absolutePath, packagedOut.absolutePath) + capyAbis)
    inputs.file(script)
    inputs.files(rootDir.resolve("../../Cargo.lock"), rootDir.resolve("../../Cargo.toml"), rootDir.resolve("../../THIRD_PARTY_NOTICES.md"), rootDir.resolve("../../assets/models/selection.bin"), rootDir.resolve("../layer-android-gpu/Cargo.toml"))
    inputs.files(fileTree(rootDir.resolve("../../crates")) { include("**/Cargo.toml") })
    inputs.files(fileTree(rootDir.resolve("../../vendor")) { include("**/Cargo.toml", "**/LICENSE*", "**/COPYING*") })
    inputs.files(fileTree(rootDir.resolve("../../tools/build")) { include("dependency-notices.mjs", "packaged-files.mjs", "about.toml", "licenses/**") })
    inputs.files(fileTree(rootDir.resolve("../../assets/fonts")), rootDir.resolve("../../crates/font-library/data/library.json"))
    inputs.property("abi", capyAbis)
    inputs.property("rustVersion", providers.exec { commandLine("rustc", "--version") }.standardOutput.asText)
    outputs.dir(packagedOut)
}

val copyNotices by tasks.registering(Sync::class) {
    from(rootDir.resolve("../..")) {
        include("LICENSE", "LICENSE-MIT", "LICENSE-APACHE", "BRANDING.md", "THIRD_PARTY_NOTICES.md")
    }
    into(layout.buildDirectory.dir("generated/capy/assets/licenses"))
}
val copyPackagedFiles by tasks.registering(Sync::class) {
    dependsOn(generateRustNotices)
    from(layout.buildDirectory.dir("generated/capy/packaged"))
    into(layout.buildDirectory.dir("generated/capy/assets/packaged"))
}
tasks.named("preBuild") { dependsOn(copyNotices, copyPackagedFiles) }

dependencies {
    testImplementation("junit:junit:4.13.2")
}
