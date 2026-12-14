package android.graphics

class Bitmap {
    enum class Config { ARGB_8888 }

    @Suppress("UNUSED_PARAMETER")
    fun getPixels(pixels: IntArray, offset: Int, stride: Int, x: Int, y: Int, width: Int, height: Int) {}
    fun recycle() {}

    companion object {
        @Suppress("UNUSED_PARAMETER")
        @JvmStatic fun createBitmap(width: Int, height: Int, config: Config): Bitmap = Bitmap()
    }
}

class Canvas(@Suppress("UNUSED_PARAMETER") bitmap: Bitmap)
