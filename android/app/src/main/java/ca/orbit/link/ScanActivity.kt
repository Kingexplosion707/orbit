package ca.orbit.link

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.graphics.ImageFormat
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.media.ImageReader
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.view.Gravity
import android.view.Surface
import android.view.TextureView
import android.widget.FrameLayout
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader

/** A small QR scanner, so no scanning library or Google service is needed. */
class ScanActivity : Activity(), TextureView.SurfaceTextureListener {
    private val thread = HandlerThread("scan").apply { start() }
    private val bg = Handler(thread.looper)
    private lateinit var view: TextureView
    private var camera: CameraDevice? = null
    private var reader: ImageReader? = null
    private var done = false

    override fun onCreate(b: Bundle?) {
        super.onCreate(b)
        view = TextureView(this)
        val f = FrameLayout(this)
        f.addView(view)
        f.addView(Ui.text(this, "Point at the Android code in Orbit on your PC", 17f).apply { gravity = Gravity.CENTER; setPadding(48, 48, 48, 120) }, FrameLayout.LayoutParams(-1, -2, Gravity.BOTTOM))
        setContentView(f)
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) view.surfaceTextureListener = this
        else requestPermissions(arrayOf(Manifest.permission.CAMERA), 1)
    }

    override fun onRequestPermissionsResult(c: Int, p: Array<String>, r: IntArray) {
        if (r.firstOrNull() == PackageManager.PERMISSION_GRANTED) recreate() else finish()
    }

    @Suppress("MissingPermission", "DEPRECATION")
    override fun onSurfaceTextureAvailable(t: SurfaceTexture, w: Int, h: Int) {
        val m = getSystemService(CameraManager::class.java)
        val id = m.cameraIdList.firstOrNull { m.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK } ?: m.cameraIdList.firstOrNull() ?: return finish()
        t.setDefaultBufferSize(1280, 720)
        // The preview is a landscape picture in a portrait view: fill and crop.
        val scale = maxOf(w / 720f, h / 1280f)
        view.setTransform(android.graphics.Matrix().apply { setScale(720f * scale / w, 1280f * scale / h, w / 2f, h / 2f) })
        val r = ImageReader.newInstance(1280, 720, ImageFormat.YUV_420_888, 2).also { reader = it }
        val qr = QRCodeReader()
        val hints = mapOf(DecodeHintType.TRY_HARDER to true, DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE))
        r.setOnImageAvailableListener({
            val i = it.acquireLatestImage() ?: return@setOnImageAvailableListener
            val text = i.use { img ->
                val p = img.planes[0]
                val data = ByteArray(p.buffer.remaining()).also(p.buffer::get)
                runCatching { qr.decode(BinaryBitmap(HybridBinarizer(PlanarYUVLuminanceSource(data, p.rowStride, data.size / p.rowStride, 0, 0, img.width, minOf(img.height, data.size / p.rowStride), false))), hints).text }.getOrNull()
            }
            if (text != null && !done) runOnUiThread { if (!done && Core.pair(Uri.parse(text))) { done = true; finish() } }
        }, bg)
        m.openCamera(id, object : CameraDevice.StateCallback() {
            override fun onOpened(c: CameraDevice) {
                camera = c
                val s = Surface(t)
                c.createCaptureSession(listOf(s, r.surface), object : CameraCaptureSession.StateCallback() {
                    override fun onConfigured(x: CameraCaptureSession) {
                        val q = c.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                            addTarget(s); addTarget(r.surface)
                            set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                        }
                        runCatching { x.setRepeatingRequest(q.build(), null, bg) }
                    }
                    override fun onConfigureFailed(x: CameraCaptureSession) = finish()
                }, bg)
            }
            override fun onDisconnected(c: CameraDevice) = c.close()
            override fun onError(c: CameraDevice, e: Int) { c.close(); finish() }
        }, bg)
    }

    override fun onSurfaceTextureSizeChanged(t: SurfaceTexture, w: Int, h: Int) {}
    override fun onSurfaceTextureDestroyed(t: SurfaceTexture) = true
    override fun onSurfaceTextureUpdated(t: SurfaceTexture) {}
    override fun onStop() {
        super.onStop()
        camera?.close()
        if (camera != null && !done) finish()
    }
    override fun onDestroy() { reader?.close(); thread.quitSafely(); super.onDestroy() }
}
