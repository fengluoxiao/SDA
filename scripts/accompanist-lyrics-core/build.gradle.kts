plugins { kotlin("multiplatform") version "2.3.0" }
repositories { mavenCentral() }
kotlin {
    js(IR) { nodejs(); binaries.executable(); useCommonJs() }
    sourceSets {
        jsMain.dependencies {
            implementation("com.mocharealm.accompanist:lyrics-core:0.5.1")
            implementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.10.0")
        }
    }
}
