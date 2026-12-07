package dev.collie.prototype

import android.os.Bundle
import dev.rune.RuneActivity

class CollieActivity : RuneActivity() {
    override fun nativeLibraryName(): String = "collie"

    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary(nativeLibraryName())
        setPrivateDirectory(noBackupFilesDir.absolutePath)
        super.onCreate(savedInstanceState)
    }

    private external fun setPrivateDirectory(path: String)
}
