import java.io.File

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "com.inkmark.pdf"
    compileSdk = 37

    defaultConfig {
        applicationId = "com.inkmark.pdf"
        minSdk = 26
        targetSdk = 37
        versionCode = 1
        versionName = "1.0.0"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
        buildConfig = true
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
        unitTests.all { testTask ->
            testTask.doFirst {
                val isWin = System.getProperty("os.name").orEmpty().lowercase().contains("win")
                if (isWin && testTask.classpath.files.any { it.absolutePath.any { ch -> ch.code > 127 } }) {
                    val stageRoot = File(System.getProperty("java.io.tmpdir"), "inkmark_unit_test_cp")
                    stageRoot.deleteRecursively()
                    stageRoot.mkdirs()
                    var idx = 0
                    val remapped = testTask.classpath.files.map { file ->
                        if (file.absolutePath.any { ch -> ch.code > 127 } && file.exists()) {
                            val target = File(stageRoot, "e${idx++}_${if (file.isDirectory) "dir" else file.name}")
                            if (file.isDirectory) {
                                file.copyRecursively(target, overwrite = true)
                            } else {
                                file.copyTo(target, overwrite = true)
                            }
                            target
                        } else {
                            file
                        }
                    }
                    testTask.classpath = files(remapped)
                }
            }
        }
    }
}

dependencies {
    implementation(platform("androidx.compose:compose-bom:2025.04.01"))
    implementation("androidx.activity:activity-compose:1.10.1")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.9.1")
    implementation("androidx.lifecycle:lifecycle-runtime-compose:2.9.1")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.10.2")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.10.2")
}
