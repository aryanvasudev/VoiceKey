package com.voicekey.app.audio

import android.annotation.SuppressLint
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.MediaRecorder
import android.util.Log
import java.io.ByteArrayOutputStream
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.concurrent.thread
import kotlin.math.abs
import kotlin.math.sqrt

/**
 * High-performance 16kHz 16-bit mono PCM audio capture using Android AudioRecord.
 * Includes a 200ms pre-roll circular buffer to prevent clipping initial consonants.
 */
class VoiceKeyAudioRecorder(
    private val sampleRate: Int = 16000,
    private val preRollMs: Int = 200
) {
    private val TAG = "VoiceKeyAudioRecorder"

    private val channelConfig = AudioFormat.CHANNEL_IN_MONO
    private val audioFormat = AudioFormat.ENCODING_PCM_16BIT

    private val isRecording = AtomicBoolean(false)
    private var audioRecord: AudioRecord? = null
    private var recordingThread: Thread? = null

    // Pre-roll buffer: 16000 samples/sec * 2 bytes/sample * 0.200s = 6400 bytes
    private val preRollCapacityBytes = (sampleRate.coerceAtLeast(1) * 2 * (preRollMs.coerceAtLeast(0) / 1000.0)).toInt()
    private val preRollBuffer = ByteArray(preRollCapacityBytes)
    private var preRollHead = 0
    private var preRollFilled = false

    private val maxCapturedBytes = sampleRate.coerceAtLeast(16000) * 2 * 600 // 10 min max
    private val capturedAudio = ByteArrayOutputStream()
    private val lock = Any()

    /**
     * Push audio bytes into the circular pre-roll buffer when idle.
     */
    fun pushPreRoll(data: ByteArray, offset: Int = 0, length: Int = data.size) {
        if (preRollCapacityBytes <= 0 || length <= 0) return
        val safeOffset = offset.coerceIn(0, data.size)
        val safeEnd = (safeOffset + length).coerceAtMost(data.size)
        synchronized(lock) {
            for (i in safeOffset until safeEnd) {
                preRollBuffer[preRollHead] = data[i]
                preRollHead = (preRollHead + 1) % preRollCapacityBytes
                if (preRollHead == 0) {
                    preRollFilled = true
                }
            }
        }
    }

    /**
     * Start recording audio from the microphone asynchronously.
     *
     * @param onAmplitude Optional callback for real-time normalized audio amplitude (0.0 to 1.0)
     */
    @SuppressLint("MissingPermission")
    @Synchronized
    fun start(onAmplitude: ((Float) -> Unit)? = null) {
        if (isRecording.get()) {
            Log.w(TAG, "Recording is already in progress.")
            return
        }

        val minBufferSize = AudioRecord.getMinBufferSize(sampleRate, channelConfig, audioFormat)
        if (minBufferSize <= 0) {
            throw IllegalStateException("AudioRecord.getMinBufferSize failed (code=$minBufferSize)")
        }
        val bufferSize = maxOf(minBufferSize, sampleRate * 2 / 10) // At least 100ms buffer

        val record = AudioRecord(
            MediaRecorder.AudioSource.VOICE_RECOGNITION,
            sampleRate,
            channelConfig,
            audioFormat,
            bufferSize
        )

        if (record.state != AudioRecord.STATE_INITIALIZED) {
            record.release()
            throw IllegalStateException("Failed to initialize AudioRecord (state=${record.state})")
        }

        synchronized(lock) {
            capturedAudio.reset()
            if (preRollCapacityBytes > 0) {
                if (preRollFilled) {
                    capturedAudio.write(preRollBuffer, preRollHead, preRollCapacityBytes - preRollHead)
                    if (preRollHead > 0) {
                        capturedAudio.write(preRollBuffer, 0, preRollHead)
                    }
                } else if (preRollHead > 0) {
                    capturedAudio.write(preRollBuffer, 0, preRollHead)
                }
            }
            preRollHead = 0
            preRollFilled = false
        }

        try {
            record.startRecording()
            if (record.recordingState != AudioRecord.RECORDSTATE_RECORDING) {
                record.release()
                throw IllegalStateException("AudioRecord did not enter RECORDSTATE_RECORDING (state=${record.recordingState})")
            }
        } catch (e: Exception) {
            try {
                record.release()
            } catch (_: Exception) {
            }
            throw e
        }

        audioRecord = record
        isRecording.set(true)

        recordingThread = thread(name = "VoiceKeyAudioRecordThread", priority = Thread.MAX_PRIORITY) {
            val chunk = ByteArray(1024)
            while (isRecording.get()) {
                val bytesRead = record.read(chunk, 0, chunk.size)
                if (bytesRead > 0) {
                    synchronized(lock) {
                        val remaining = (maxCapturedBytes - capturedAudio.size()).coerceAtLeast(0)
                        if (remaining > 0) {
                            capturedAudio.write(chunk, 0, minOf(bytesRead, remaining))
                        }
                    }

                    // Calculate amplitude for UI animation
                    val samples = bytesRead / 2
                    if (onAmplitude != null && samples > 0) {
                        var sumSquares = 0.0
                        var maxPeak = 0
                        for (i in 0 until samples) {
                            val sample = (chunk[i * 2].toInt() and 0xFF) or (chunk[i * 2 + 1].toInt() shl 8)
                            val shortVal = sample.toShort()
                            val absVal = abs(shortVal.toInt())
                            if (absVal > maxPeak) maxPeak = absVal
                            sumSquares += shortVal.toDouble() * shortVal.toDouble()
                        }
                        val rms = sqrt(sumSquares / samples) / 32768.0
                        val peak = maxPeak / 32768.0f
                        val rawAmp = (rms * 3.0 + peak * 0.5).toFloat()
                        val normalizedAmp = if (rawAmp.isFinite()) rawAmp.coerceIn(0.0f, 1.0f) else 0.0f
                        onAmplitude(normalizedAmp)
                    }
                } else if (bytesRead == 0) {
                    try {
                        Thread.sleep(5)
                    } catch (_: InterruptedException) {
                        break
                    }
                } else {
                    Log.e(TAG, "AudioRecord error code: $bytesRead")
                    break
                }
            }
        }
    }

    /**
     * Stop recording and return the complete captured 16kHz 16-bit mono PCM bytes.
     */
    @Synchronized
    fun stop(): ByteArray {
        if (!isRecording.get()) {
            synchronized(lock) {
                preRollHead = 0
                preRollFilled = false
                return capturedAudio.toByteArray()
            }
        }

        isRecording.set(false)
        try {
            audioRecord?.stop()
        } catch (e: Exception) {
            Log.e(TAG, "Error stopping AudioRecord", e)
        }

        try {
            recordingThread?.join(1500)
        } catch (e: InterruptedException) {
            Thread.currentThread().interrupt()
        }

        try {
            audioRecord?.release()
        } catch (e: Exception) {
            Log.e(TAG, "Error releasing AudioRecord", e)
        }
        audioRecord = null
        recordingThread = null

        synchronized(lock) {
            preRollHead = 0
            preRollFilled = false
            return capturedAudio.toByteArray()
        }
    }

    /**
     * Whether audio capture is actively running.
     */
    fun isRecording(): Boolean = isRecording.get()
}
