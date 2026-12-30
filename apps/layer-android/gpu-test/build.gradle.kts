plugins {
    id("com.android.test")
}

android {
    namespace = "art.capycanvas.gpu.test"
    compileSdk = 37
    buildToolsVersion = "37.0.0"
    targetProjectPath = ":gpu"
    defaultConfig {
        minSdk = 31
        targetSdk = 37
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        testInstrumentationRunnerArguments["capyPackage"] = providers.gradleProperty("capyApplicationId").getOrElse("art.capycanvas.gpu")
    }
    sourceSets["main"].assets.srcDirs("../../../crates/layer-workspace/tests/compat/1.0.15", "../../../crates/layer-workspace/tests/fixtures",
        "../../../crates/layer-core/tests/compat/1.1.0")
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    experimentalProperties["android.experimental.self-instrumenting"] = true
}

dependencies {
    implementation("junit:junit:4.13.2")
    implementation("androidx.test:runner:1.7.0")
    implementation("androidx.test.ext:junit:1.3.0")
}
