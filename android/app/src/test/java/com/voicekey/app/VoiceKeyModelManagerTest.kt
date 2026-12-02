package com.voicekey.app

import com.voicekey.app.model.VoiceKeyModelManager
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

class VoiceKeyModelManagerTest {

    @get:Rule
    val tempFolder = TemporaryFolder()

    @Test
    fun testSha256ChecksumCalculation() {
        val testFile = tempFolder.newFile("test_sample.txt")
        testFile.writeText("hello")

        val hash = VoiceKeyModelManager.calculateSha256(testFile)
        // Known SHA-256 of "hello"
        assertEquals("2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824", hash)
    }

    @Test
    fun testSha256EmptyFile() {
        val emptyFile = tempFolder.newFile("empty.bin")
        val hash = VoiceKeyModelManager.calculateSha256(emptyFile)
        // Known SHA-256 of empty file
        assertEquals("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855", hash)
    }

    @Test
    fun testPresetsRegistry() {
        val presets = VoiceKeyModelManager.PRESETS
        assertEquals(3, presets.size)

        val tiny = presets.first { it.id == "tiny.en" }
        assertEquals("ggml-tiny.en.bin", tiny.filename)
        assertEquals("921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f", tiny.expectedSha256)
        assertTrue(tiny.sizeBytes > 70_000_000L)

        val base = presets.first { it.id == "base.en" }
        assertEquals("ggml-base.en.bin", base.filename)
        assertEquals("a03779c86df3323075f5e796cb2ce5029f00ec8869eee3fdfb897afe36c6d002", base.expectedSha256)

        val small = presets.first { it.id == "small.en" }
        assertEquals("ggml-small.en.bin", small.filename)
        assertEquals("c6138d6d58ecc8322097e0f987c32f1be8bb0a18532a3f88f734d1bbf9c41e5d", small.expectedSha256)
        assertTrue(small.sizeBytes > 400_000_000L)
        assertTrue(presets.all { it.url.startsWith("https://") })
    }
}
