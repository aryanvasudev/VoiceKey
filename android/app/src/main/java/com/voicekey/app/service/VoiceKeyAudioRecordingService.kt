package com.voicekey.app.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import com.voicekey.app.R

/**
 * Foreground Service guaranteeing microphone privacy compliance and audio recording lifecycle
 * on Android 10+ (API 29+ / Android 14 API 34).
 */
class VoiceKeyAudioRecordingService : Service() {

    private var isForegroundActive = false

    override fun onCreate() {
        super.onCreate()
        createNotificationChannel()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val action = intent?.action ?: ACTION_START
        val notification = buildForegroundNotification()

        if (!isForegroundActive) {
            try {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                    startForeground(
                        NOTIFICATION_ID,
                        notification,
                        ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
                    )
                } else {
                    startForeground(NOTIFICATION_ID, notification)
                }
                isForegroundActive = true
            } catch (e: Exception) {
                android.util.Log.e("VoiceKeyService", "Failed to start foreground mic service", e)
                stopSelf()
                return START_NOT_STICKY
            }
        }

        if (action == ACTION_STOP) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            isForegroundActive = false
            stopSelf()
            return START_NOT_STICKY
        }

        return START_NOT_STICKY
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onDestroy() {
        if (isForegroundActive) {
            stopForeground(STOP_FOREGROUND_REMOVE)
            isForegroundActive = false
        }
        super.onDestroy()
    }

    private fun createNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "VoiceKey Dictation Service",
                NotificationManager.IMPORTANCE_LOW
            ).apply {
                description = "Shows active status when VoiceKey is listening for speech"
                setShowBadge(false)
            }
            val manager = getSystemService(NotificationManager::class.java)
            manager?.createNotificationChannel(channel)
        }
    }

    private fun buildForegroundNotification(): Notification {
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle(getString(R.string.recording_notification_title))
            .setContentText(getString(R.string.recording_notification_text))
            .setSmallIcon(android.R.drawable.ic_btn_speak_now)
            .setOngoing(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .build()
    }

    companion object {
        const val CHANNEL_ID = "voicekey_mic_channel"
        const val NOTIFICATION_ID = 2001

        const val ACTION_START = "com.voicekey.app.action.START_RECORDING"
        const val ACTION_STOP = "com.voicekey.app.action.STOP_RECORDING"

        /**
         * Start the foreground audio recording service.
         */
        @JvmStatic
        fun start(context: Context) {
            try {
                val intent = Intent(context, VoiceKeyAudioRecordingService::class.java).apply {
                    action = ACTION_START
                }
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    context.startForegroundService(intent)
                } else {
                    context.startService(intent)
                }
            } catch (e: Exception) {
                android.util.Log.w("VoiceKeyService", "Unable to start foreground service: ${e.message}")
            }
        }

        /**
         * Stop the foreground audio recording service.
         */
        @JvmStatic
        fun stop(context: Context) {
            try {
                context.stopService(Intent(context, VoiceKeyAudioRecordingService::class.java))
            } catch (_: Exception) {
            }
        }
    }
}
